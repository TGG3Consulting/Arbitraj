//! Файл: venues/bsc_dex/connection.rs
//! Что делает: «Проверить подключение» площадки DEX — узел по HTTP (сеть, номер блока), узел по WebSocket
//! (сеть, подписка newHeads получает блок), поддержка eth_simulateV1 (без неё налоги монет не проверить — торговли
//! нет, ответ техлида в Issue #7), доступ к истории состояния для включённых видов пулов V4 (блок развёртывания
//! менеджера по eth_getCode — pools/deploy_block.rs; без архивного узла пулы V4 не найти), кошелёк (ключ → адрес,
//! баланс BNB), резервный узел HTTP и WebSocket и Multicall3 (connection_extra.rs), синхронизация узла и возраст
//! головы (connection_sync.rs, решение 121), модель газа сети (connection_gas.rs, решение 433), подписка logs по
//! WebSocket (connection_events.rs, решение 435), сброс разрешения расчётной монеты Ethereum (connection_approve.rs),
//! значения из общей области (connection_inherit.rs, аудит settle-node п. 8 — сведение). Ответ — «Подключено»
//! или точная причина по каждой части.
//! Кто вызывает: mod.rs (контракт: check_connection) ← api (кнопка на экране «Площадки»).
//! От чего зависит: ctx.rs, node/rpc.rs, node/ws.rs, wallet/signer.rs, wallet/balances.rs, pools/deploy_block.rs, pools/families.rs,
//! directory/check.rs (индексатор справочника пулов).
//! Настройки: dex.evm_chain_id (сверка сети узла, решение 416; node/chain_id.rs), bsc.node_http_url, bsc.node_ws_url, http.timeout_ms, venue.ws_silence_ms [bsc_dex],
//! feed.stale_after_ms [bsc_dex] (сколько ждать блок по подписке), dex.pool_enabled, dex.pool_manager [V4], dex.history_scan; секреты bsc.node_*_key, bsc_dex.wallet_key.
//!
//! Методы: eth_chainId, eth_blockNumber, eth_subscribe newHeads, eth_simulateV1, eth_getCode —
//! https://github.com/ethereum/execution-apis/tree/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth ;
//! так проверку предлагает research/flow/bsc_dex.md, схема адаптера п. 9.

use std::time::Duration;

use alloy_primitives::U64;
use serde_json::json;

use crate::gateway::contract::ConnectionCheck;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::ctx::Ctx;
use super::node::chain_id::same_chain;
use super::node::rpc;
use super::node::ws::Conn;
use super::pools::deploy_block;
use super::pools::families;
use super::wallet::{balances, signer};

/// Полная проверка. Возвращает: ConnectionCheck (ok — только если все части в порядке). Ошибок нет.
pub async fn check(ctx: &Ctx) -> ConnectionCheck {
    let parts = [
        // Решение 416: сеть площадки из настроек (dex.chain, dex.evm_chain_id).
        ("Сеть площадки", super::node::chain_id::describe(ctx)),
        ("Узел HTTP", http(ctx).await),
        // Решение 433: модель газа сети (dex.gas_mode; Arbitrum — части газа NodeInterface).
        ("Газ сети", super::connection_gas::check(ctx).await),
        (
            "Синхронизация узла",
            super::connection_sync::check(ctx).await,
        ),
        ("Узел WebSocket", ws(ctx).await),
        // Решение 435 (433-м): узел по WebSocket принимает подписку logs (события пулов).
        (
            "События по WebSocket",
            super::connection_events::check(ctx).await,
        ),
        (
            "Резервный узел HTTP",
            super::connection_extra::backup_http(ctx).await,
        ),
        (
            "Резервный узел WebSocket",
            super::connection_extra::backup_ws(ctx).await,
        ),
        ("Multicall3", super::connection_extra::multicall3(ctx).await),
        (
            "Обёртка нативной монеты",
            super::connection_extra::native_wrapped(ctx).await,
        ),
        (
            "Справочник пулов (индексатор)",
            super::directory::check::check(ctx).await,
        ),
        ("Симуляция", simulate(ctx).await),
        ("История состояния", history(ctx).await),
        ("Кошелёк", wallet(ctx).await),
        // Ethereum: USDT требует approve(0) перед сменой ненулевого разрешения (connection_approve.rs).
        ("Сброс разрешения", super::connection_approve::check(ctx)),
        // Аудит settle-node п. 8: какие значения площадка берёт из общей области (сведение, на итог не влияет).
        (
            "Значения из общей области",
            super::connection_inherit::check(ctx),
        ),
    ];
    let ok = parts.iter().all(|(_, r)| r.is_ok());
    let mut details = parts
        .iter()
        .map(|(name, r)| match r {
            Ok(s) => format!("{name}: {s}"),
            Err(e) => format!("{name}: ОШИБКА — {e}"),
        })
        .collect::<Vec<_>>()
        .join("; ");
    if let Some(result) = super::hashflow::connection(ctx).await {
        details.push_str("; Hashflow RFQ: ");
        details.push_str(&result.unwrap_or_else(|e| e));
    }
    // Angstrom: тишина и свой Ping потока аттестаций против времени блока сети (pools/angstrom_check.rs).
    for status in super::pools::angstrom_check::connection(ctx).await {
        details.push_str("; ");
        details.push_str(&status);
    }
    // Аудит RFQ п.18: Ryze — интервал книги против срока уровней (предупреждение текстом).
    if let Some(status) = super::ryze::connection(ctx) {
        details.push_str("; Ryze: ");
        details.push_str(&status);
    }
    for status in super::pools::ethervista_reserve::connection(ctx).await {
        details.push_str("; ");
        details.push_str(&status);
    }
    ConnectionCheck {
        ok,
        details: if ok {
            format!("Подключено. {details}")
        } else {
            details
        },
    }
}

/// Узел по HTTP: сеть (eth_chainId = dex.evm_chain_id, решение 416) и номер блока. Возвращает: описание или текст причины.
async fn http(ctx: &Ctx) -> Result<String, String> {
    let chain: U64 = rpc::call(ctx, "eth_chainId", json!([]))
        .await
        .map_err(|e| e.message)?;
    same_chain(ctx, chain.to())?;
    let block: U64 = rpc::call(ctx, "eth_blockNumber", json!([]))
        .await
        .map_err(|e| e.message)?;
    Ok(format!("сеть {chain}, блок {block}"))
}

/// Узел по WebSocket: сеть (dex.evm_chain_id, решение 416) и блок по подписке newHeads за feed.stale_after_ms.
async fn ws(ctx: &Ctx) -> Result<String, String> {
    let run = async {
        let conn = Conn::open(ctx, "check").await?;
        let chain: U64 = conn.request("eth_chainId", json!([])).await?;
        same_chain(ctx, chain.to()).map_err(|m| ctx.err(ErrorCode::BadResponse, m))?;
        let mut sub = conn.subscribe(json!(["newHeads"])).await?;
        let wait = Duration::from_millis(ctx.int("feed.stale_after_ms")?);
        match tokio::time::timeout(wait, sub.rx.recv_own()).await {
            Ok(Some(_)) => Ok::<_, crate::gateway::errors::GatewayError>(format!(
                "сеть {chain}, подписка newHeads получает блоки"
            )),
            Ok(None) => Err(ctx.err(
                ErrorCode::Unreachable,
                conn.end_reason().unwrap_or_default(),
            )),
            Err(_) => Err(ctx.err(
                ErrorCode::StaleData,
                format!(
                    "подписка newHeads не прислала блок за {} мс (feed.stale_after_ms)",
                    wait.as_millis()
                ),
            )),
        }
    };
    run.await.map_err(|e| e.message)
}

/// Поддержка eth_simulateV1: пустой блок вызовов на «latest» (execution-apis src/eth/execute.yaml, eth_simulateV1).
/// Любая ошибка узла — проверка налогов невозможна. Возвращает: описание или текст причины.
async fn simulate(ctx: &Ctx) -> Result<String, String> {
    let payload = json!({ "blockStateCalls": [{ "calls": [] }], "validation": false });
    let r: GatewayResult<serde_json::Value> =
        rpc::call(ctx, "eth_simulateV1", json!([payload, "latest"])).await;
    match r {
        Ok(_) => Ok("узел поддерживает eth_simulateV1".into()),
        Err(e) => Err(format!(
            "узел не поддерживает eth_simulateV1 — проверка налогов невозможна, торговли нет ({})",
            e.message
        )),
    }
}

/// Доступ к истории состояния для каждого включённого вида с историей по блоку развёртывания (pools/deploy_block.rs
/// origin: V4 — dex.pool_manager, Ekubo — dex.ekubo_core, Aqua — dex.factory; прочим видам истории нет и их адрес
/// не требуется): блок уже найден — код на нём должен читаться; не найден — поиск (и запись в SQLite).
/// Возвращает: описание или текст причины (в том числе «нужен архивный узел»).
async fn history(ctx: &Ctx) -> Result<String, String> {
    let mut parts = Vec::new();
    // История V4 необязательна (решение 58): пулы V4 — из справочника; узел с историей нужен, только если она включена.
    if !ctx.flag("dex.history_scan").unwrap_or(false) {
        return Ok("не нужна: история пулов не читается (dex.history_scan)".into());
    }
    for f in families::all(ctx)
        .into_iter()
        .filter(|f| ctx.dex_flag("dex.pool_enabled", f.id).unwrap_or(false))
    {
        // Решение арбитра 29.11.2026: адрес истории — своей настройкой вида; у видов без истории — не требуется
        // (раньше dex.pool_manager требовался у всех, кроме V2/V3/Slipstream, — ложная ошибка у Aqua и прочих).
        let Some(origin) = deploy_block::origin(f) else {
            continue;
        };
        let manager = ctx
            .dex_addr(origin.setting, f.id)
            .map_err(|e| format!("{}: {}", f.title, e.message))?;
        let block = match deploy_block::stored(ctx, f, manager).await {
            Some(b) => {
                let has = deploy_block::has_code(ctx, manager, b, origin).await;
                match has.map_err(|e| format!("{}: {}", f.title, e.message))? {
                    true => b,
                    false => {
                        let node = "пустой код на блоке развёртывания";
                        return Err(format!(
                            "{}: {}",
                            f.title,
                            deploy_block::no_history(b, node, origin)
                        ));
                    }
                }
            }
            None => deploy_block::get(ctx, f, manager, origin)
                .await
                .map_err(|e| format!("{}: {}", f.title, e.message))?,
        };
        parts.push(format!("{} — с блока {block}", f.title));
    }
    if parts.is_empty() {
        return Ok("не нужна: видов с историей (V4, Ekubo, Aqua) не включено".into());
    }
    Ok(format!(
        "узел отдаёт старое состояние; история V4: {}",
        parts.join(", ")
    ))
}

/// Кошелёк окружения (решение 132: у вида на счёт — кошелёк счёта; без привязки — кошелёк строки «пробы»): ключ из
/// секретов → адрес, баланс монеты газа (dex.gas_ticker).
async fn wallet(ctx: &Ctx) -> Result<String, String> {
    let run = async {
        let name = ctx.wallet()?.name;
        let addr = signer::address(ctx)?;
        let bnb = balances::bnb(ctx, addr).await?;
        // Аудит 28.11.2026: подпись — тикер газа площадки (dex.gas_ticker), не зашитое «BNB».
        let unit = super::gas_ticker::label(ctx);
        GatewayResult::Ok(format!("«{name}»: адрес {addr}, {unit} {bnb}"))
    };
    run.await.map_err(|e| e.message)
}
