//! Файл: venues/bsc_dex/pools/created.rs
//! Что делает: новые пулы «монета — USDT / промежуточная» в реальном времени, между обновлениями справочника
//! индексатора (решение 58). Подписка на события создания со встречным токеном в индексированном поле (PairCreated V2,
//! PoolCreated V3 своих фабрик, Initialize V4 своих менеджеров — только подключённых DEX); событие с монетой подписки
//! (адрес монеты в индексированном поле) — пул из самого события, проверка на узле (verify.rs) и подключение к
//! подписке (attach.rs) — created_log.rs. Пулы чужих монет не трогаются.
//! Кто вызывает: pools/market.rs.
//! От чего зависит: ctx.rs, node/ws.rs, created_log.rs, discover.rs (Scanned), listen.rs, settings_wait.rs (пауза
//! переподключения не задана — ожидание на лету, наблюдатель не завершается).
//! Форма подписки по событию — created_wide.rs (токены не индексированы — подписка на все события источника).
//! Настройки: dex.factory, dex.pool_manager [DEX], venue.ws_reconnect_pause_ms [bsc_dex].
//!
//! События создания и фильтр по USDT — research/flow/bsc_dex.md (схема п. 2), research/flow/bsc_v4.md (схема п. 2).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::{Address, B256};
use serde_json::{Value, json};

use crate::core::types::PoolRef;
use crate::storage::journal::Level;

use super::super::node::source::Link;
use super::created_log;
use super::discover::Scanned;
use super::listen::Pools;

/// Что знает наблюдатель за новыми пулами.
#[derive(Clone)]
pub struct Watch {
    pub coins: HashMap<Address, String>,
    pub usdt: Address,
    pub scanned: Scanned,
    /// Пулы, у которых уже есть слушатель.
    pub known: Arc<Mutex<HashSet<PoolRef>>>,
    /// Задачи слушателей новых пулов (останавливаются вместе с подпиской на рынок).
    pub tasks: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    /// Пачки найденных позже пулов по виду (attach.rs): общие для всех наблюдателей.
    pub late: super::attach::Late,
}

/// Работает постоянно: подписка на события создания, слушатели новых пулов. Изменение dex.* или источника событий
/// (bsc.pool_events_source, решение 68) — фильтры пересобираются (сессия закрывается и открывается заново без паузы; пачка изменений — одно переоткрытие, решение 279); нет подключённых DEX — подписки нет, ждём
/// изменения dex.* (без переподключений впустую). Ошибок не возвращает: всё — в журнал.
pub async fn run(p: Pools, w: Watch) {
    let mut changes = p
        .ctx
        .watch(vec!["dex.".into(), "bsc.pool_events_source".into()]);
    let mut told_empty = false;
    loop {
        let list = filters(&p, w.usdt).await;
        if list.is_empty() {
            if !told_empty {
                let msg =
                    "Новые пулы: нет подключённых DEX — подписки нет до изменения настроек dex.*";
                p.ctx.log(Level::Info, "dex.pool", msg, None).await;
                told_empty = true;
            }
            if changes.next_batch().await.is_none() {
                return;
            }
            continue;
        }
        told_empty = false;
        let why = tokio::select! {
            why = session(&p, &w, list) => why,
            c = changes.next_batch() => match c {
                None => return,
                Some(_) => continue, // настройки DEX изменились — новые фильтры сразу
            },
        };
        p.ctx
            .log(Level::Warn, "venue.ws", format!("Новые пулы: {why}"), None)
            .await;
        // Не задана — ждём её на лету (как fee_watch.rs, listen.rs: settings_wait), а не завершаемся навсегда молча.
        let read = || p.ctx.int("venue.ws_reconnect_pause_ms");
        let Some(ms) =
            super::super::settings_wait::until_ok(&p.ctx, "Новые пулы", "venue.ws", read).await
        else {
            return;
        };
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

/// Одна сессия до обрыва: подписки по фильтрам, каждое событие с монетой подписки — пул проверяется на узле и
/// подключается (created_log.rs). Принимает: фильтры. Возвращает причину конца.
async fn session(p: &Pools, w: &Watch, list: Vec<Value>) -> String {
    // Источник — как у пулов (bsc.pool_events_source, решение 68): WebSocket или квитанции блоков.
    let conn = match Link::open(&p.ctx, &p.feed, &p.heads, &p.out, "created").await {
        Ok(c) => c,
        Err(e) => return e.message,
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let mine: Arc<HashSet<B256>> = Arc::new(
        w.coins
            .keys()
            .map(|a| B256::left_padding_from(a.as_slice()))
            .collect(),
    );
    let quote_topic = B256::left_padding_from(w.usdt.as_slice());
    for filter in list {
        match conn.subscribe(json!(["logs", filter])).await {
            Ok(mut sub) => {
                let tx = tx.clone();
                let mine = mine.clone();
                tokio::spawn(async move {
                    while let Some(raw) = sub.rx.recv().await {
                        if relevant_for_quote(raw.get(), &mine, quote_topic) {
                            let _ = tx.send(raw.get().to_string());
                        }
                    }
                });
            }
            Err(e) => return e.message,
        }
    }
    drop(tx);
    while let Some(raw) = rx.recv().await {
        if let Err(why) = created_log::on_log(p, w, &raw).await {
            let msg = format!("Новый пул: {why}");
            p.ctx.log(Level::Warn, "dex.pool", msg, None).await;
        }
    }
    conn.end_reason()
        .unwrap_or_else(|| "подписки закрыты".into())
}

/// Касается ли событие создания монет подписки: адрес монеты — в одном из индексированных полей (topics[1..]), или
/// событие без токенов в topics (created_wide.rs, Aqua, Bancor, Balancer V1) — монету отбирает created_log.rs.
/// Принимает: сырой лог, адреса монет (32 байта). Возвращает: да/нет; лог не разобран — да (поиск безопасен,
/// пропуск — нет). Ошибок нет.
pub fn relevant(raw: &str, mine: &HashSet<B256>) -> bool {
    relevant_for_quote(raw, mine, B256::ZERO)
}

/// То же, что relevant, плюс NewExchange Uniswap V1 со встречным токеном quote в topics[1]. Принимает: сырой лог,
/// адреса монет, встречный токен (32 байта; ноль — без Uniswap V1). Возвращает: да/нет. Ошибок нет.
fn relevant_for_quote(raw: &str, mine: &HashSet<B256>, quote: B256) -> bool {
    use alloy::sol_types::SolEvent;
    match serde_json::from_str::<alloy::rpc::types::Log>(raw) {
        Ok(log) => {
            log.topics().iter().skip(1).any(|t| mine.contains(t))
            || log.topics().first().is_some_and(|t|super::balancer_v1::membership_topics().contains(t) || *t==super::balancer_v1::IBPool::LOG_NEW_POOL::SIGNATURE_HASH)
            || log.topic0().is_some_and(|h|super::aqua::topics().contains(h))
            // Токенов в topics нет (created_wide.rs): монету отбирает created_log.rs.
            || log.topic0().is_some_and(|h|super::created_wide::topics().contains(h))
            || log.topics().first()==Some(&super::bancor_legacy::ILegacy::LiquidityPoolAdded::SIGNATURE_HASH)
            || log.topics().first()==Some(&super::bancor_v3::IBancor::PoolAdded::SIGNATURE_HASH)
            || (log.topics().first()==Some(&super::uniswap_v1::IFactory::NewExchange::SIGNATURE_HASH)
            && !quote.is_zero() && log.topics().get(1)==Some(&quote))
        }
        Err(_) => true,
    }
}

/// Фильтры событий создания с USDT в token0/currency0 или token1/currency1 по подключённым DEX (families::classify):
/// V2/V3 — фабрика (dex.factory), V4 — менеджер (dex.pool_manager). Ошибок нет.
async fn filters(p: &Pools, usdt: Address) -> Vec<Value> {
    let u = B256::left_padding_from(usdt.as_slice());
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (addr, t0, v4, family) in created_log::sources(&p.ctx) {
        // Один источник у двух видов (CLPoolManager: Infinity CL и Infinity Stable) — одна подписка, вид разбирает
        // created_log::on_log.
        if !seen.insert((addr, t0)) {
            continue;
        }
        // V2/V3: токены — topics[1], topics[2]; V4: PoolId — topics[1], валюты — topics[2], topics[3].
        if family.variant == super::family_variant::Variant::BalancerV1 {
            out.push(json!({"address":addr,"topics":[t0]}));
            let topics = super::balancer_v1::membership_topics();
            let filter = json!({"topics":[topics]});
            if !out.contains(&filter) {
                out.push(filter);
            }
            continue;
        }
        if family.variant.aqua()
            || family.variant.llamma()
            || matches!(
                family.variant,
                super::family_variant::Variant::YieldBasis
                    | super::family_variant::Variant::UniswapV1
                    | super::family_variant::Variant::BancorLegacy
                    | super::family_variant::Variant::BancorV3
            )
        {
            out.push(json!({"address":addr,"topics":[t0]}));
            continue;
        }
        // Форма события (created_wide.rs): без токенов в topics — подписка на все события источника; токены в
        // topics[2..3] у не-V4 (Carbon, Metric) — ещё вариант со встречным токеном в topics[3].
        let shape = super::created_wide::shape(family);
        if shape == super::created_wide::Shape::Wide {
            out.push(json!({"address":addr,"topics":[t0]}));
            continue;
        }
        let (a, b) = if v4 {
            (
                json!([t0, Value::Null, u]),
                json!([t0, Value::Null, Value::Null, u]),
            )
        } else {
            (json!([t0, u]), json!([t0, Value::Null, u]))
        };
        out.push(json!({ "address": addr, "topics": a }));
        out.push(json!({ "address": addr, "topics": b }));
        if shape == super::created_wide::Shape::Shifted && !v4 {
            out.push(json!({ "address": addr, "topics": [t0, Value::Null, Value::Null, u] }));
        }
    }
    out
}
