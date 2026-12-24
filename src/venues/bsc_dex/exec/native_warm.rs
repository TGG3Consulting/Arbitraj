//! Файл: venues/bsc_dex/exec/native_warm.rs
//! Что делает: решение 584 (критик, Д4–Д6) — фоновые сверки с узлом, которые нужны нативному пути Uniswap V4 / Infinity,
//! чтобы перед ордером не было ни одного нового запроса:
//! - код Universal Router каждой DEX своей площадки с dex.v4_native_exec = да (pools/v4_native_ur.rs warm);
//! - код хранилища Balancer V3, к которому привязан класс 23 записей (exec/executor/live_vault.rs, решение 617);
//! - исполнитель v7 каждого кошелька площадки и исполнитель его заёмщика (exec/executor/onchain.rs, exec/flash/onchain.rs
//!   ensure — код фронта, движка, модуля, владелец, обёртка).
//!
//! Одна задача на площадку, со старта процесса (Д5: раньше подписки и цикла налогов; вселенной без бирж подписка не нужна),
//! запросы — классом Check, как у проб. Проходит при старте и при каждом изменении настроек или кошельков; сверенное не
//! перечитывается. Перед чтением сеть узла сверяется (chain_id::check_start): узел другой сети не снимет допуск заёмщика.
//! Не готово — нативный путь закрыт с причиной (pools/v4_native_gate.rs, exec/executor/pool_gate_native.rs), сделка не
//! ждёт. Нет ни DEX с включателем, ни исполнителя v7, ни DEX с привязанным хранилищем — запросов нет.
//!
//! Роутер или исполнитель v7 стал готов — монеты нативных пулов этой DEX один раз в «Перепроверить» (рынок и вселенная):
//! проба, прошедшая до сверки, получила отказ. Ставятся заявками (Recheck::coins, решение 583 М12) — цикл налогов берёт их
//! и внутри прохода; coins_later ждала бы конца прохода.
//! Узел или хранилище ключей не ответили — повтор через venue.ws_reconnect_pause_ms (не задана — при следующем изменении);
//! отказ по существу (код не тот, владелец не кошелёк) — до следующего изменения.
//! Кто вызывает: mod.rs (watch_settings — run), тесты (once, round).
//! От чего зависит: pools/{v4_native, v4_native_ur, v4_native_stamp, registry}.rs, exec/{executor, flash}/onchain.rs,
//! check/recheck.rs, node/chain_id.rs, wallet/signer.rs, parts.rs, settings/accounts, gateway/urgency.rs.
//! Настройки: venue.ws_reconnect_pause_ms, dex.executor_deploy_version [площадка], dex.v4_native_exec [DEX] — чтение.

use std::collections::BTreeSet;
use std::time::Duration;

use alloy_primitives::Address;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use crate::gateway::errors::ErrorCode;
use crate::gateway::urgency::{Urgency, scope};

use super::super::ctx::Ctx;
use super::super::node::chain_id;
use super::super::parts::Parts;
use super::super::pools::families::Proto;
use super::super::pools::registry::Registry;
use super::super::pools::v4_native::is_native;
use super::super::pools::{v4_native_stamp, v4_native_ur};
use super::super::wallet::signer;
use super::executor::code::{self, Version};
use super::executor::{live_vault, onchain};
use super::flash::onchain as flash_onchain;

/// Готовое: (DEX с включателем, что сверено — роутер или адрес исполнителя v7).
pub type Ready = BTreeSet<(String, String)>;

/// Что делает: цикл прогрева до закрытия рассылки настроек. Принимает: состояние адаптера. Ошибок нет.
pub async fn run(p: Parts) {
    let mut changes = p.ctx.settings.subscribe();
    let mut wallets = p.ctx.settings.accounts().subscribe();
    let mut told = Ready::new();
    loop {
        let again = scope(Urgency::Check, round(&p, &mut told)).await;
        let pause = p.ctx.int("venue.ws_reconnect_pause_ms").ok().filter(|_| again);
        tokio::select! {
            c = changes.recv() => if matches!(c, Err(RecvError::Closed)) { return },
            w = wallets.changed() => if w.is_err() { return },
            () = sleep(pause) => {}
        }
        // Пачка изменений — один проход.
        while !matches!(changes.try_recv(), Err(TryRecvError::Empty | TryRecvError::Closed)) {}
    }
}

/// Пауза; None — без срока. Ошибок нет.
async fn sleep(ms: Option<u64>) {
    match ms {
        Some(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
        None => std::future::pending().await,
    }
}

/// Что делает: проход — сверки (once) и, если что-то стало готово, монеты нативных пулов в «Перепроверить» (см. шапку).
/// Принимает: состояние адаптера, готовое на прошлом проходе (обновляется). Возвращает: нужен ли повтор. Ошибок нет.
pub async fn round(p: &Parts, told: &mut Ready) -> bool {
    let mut again = false;
    if pending(&p.ctx) {
        again = match chain_id::check_start(&p.ctx).await {
            Ok(()) => once(&p.ctx).await,
            Err(e) => !matches!(e.code, ErrorCode::NotConfigured | ErrorCode::BadResponse),
        };
    }
    let now = ready(&p.ctx);
    let ids: BTreeSet<&str> = now.difference(told).map(|(id, _)| id.as_str()).collect();
    if !ids.is_empty() {
        let list = coins(&p.registry, &ids);
        if !list.is_empty() {
            p.wake.coins(&list);
        }
        if let Some(u) = p.universe.get() {
            let list = coins(&u.reg, &ids);
            if !list.is_empty() {
                u.wake.coins(&list);
            }
        }
    }
    *told = now;
    again
}

/// Монеты нативных пулов и пулов Balancer V3 этих DEX в реестре. Ошибок нет.
fn coins(reg: &Registry, ids: &BTreeSet<&str>) -> Vec<Address> {
    let pools = reg.matching(|e| ids.contains(e.family.id) && (is_native(e) || e.family.proto == Proto::BalancerV3));
    let set: BTreeSet<Address> = pools.iter().flat_map(|e| [e.pool.token0, e.pool.token1]).collect();
    set.into_iter().collect()
}

/// Включённые DEX своей площадки. Ошибок нет.
fn switched(ctx: &Ctx) -> Vec<String> {
    v4_native_stamp::switched_ids(ctx).split(',').filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// Окружения исполнителей кошельков: у кошелька с заёмщиком exec_info — исполнитель заёмщика, собственный — окружение
/// обмена выручки (convert). Ошибок нет.
fn places(ctx: &Ctx) -> Vec<Ctx> {
    let mut out = Vec::new();
    for w in ctx.settings.accounts().wallets() {
        let c = ctx.with_account(&w.id);
        let own = c.borrower().is_some().then(|| Ctx { convert: true, ..c.clone() });
        out.push(c);
        out.extend(own);
    }
    out
}

/// Готовое сейчас: по каждой включённой DEX — её роутер и сверенные исполнители v7 (память, без узла). Ошибок нет.
fn ready(ctx: &Ctx) -> Ready {
    let on = switched(ctx);
    let mut out: Ready = live_vault::checked(ctx).into_iter().collect();
    if on.is_empty() {
        return out;
    }
    let v7: Vec<String> = places(ctx)
        .iter()
        .filter(|c| onchain::ready_v7(c))
        .filter_map(|c| c.exec_info().filter(|(_, v)| *v == Some(Version::V7)))
        .map(|(x, _)| format!("{x:#x}"))
        .collect();
    for id in on {
        out.extend(v7.iter().map(|x| (id.clone(), x.clone())));
        if v4_native_ur::rec_id(ctx, &id) {
            let router = ctx.dex_addr("dex.universal_router", &id).map(|a| format!("ur {a:#x}")).unwrap_or_default();
            out.insert((id, router));
        }
    }
    out
}

/// Есть что читать с узла. Ошибок нет.
fn pending(ctx: &Ctx) -> bool {
    let on = switched(ctx);
    let unknown = unknown(ctx, &on);
    live_vault::unread(ctx) || on.iter().any(|id| v4_native_ur::unread(ctx, id)) || places(ctx).iter().any(|c| due(c, unknown))
}

/// Версия адреса ещё не сверена: читать, только если на площадке ждут v7 (иначе живая площадка — как раньше). Ошибок нет.
fn unknown(ctx: &Ctx, on: &[String]) -> bool {
    !on.is_empty() || code::deploy_version(ctx) == Ok(Version::V7)
}

/// Исполнитель окружения — v7 (или версия не сверена и `unknown`) и в этом процессе не сверен. Ошибок нет.
fn due(c: &Ctx, unknown: bool) -> bool {
    c.exec_info().is_some_and(|(_, v)| v == Some(Version::V7) || (v.is_none() && unknown)) && !onchain::ready_v7(c)
}

/// Что делает: один проход сверок (см. шапку); сверенное — без запросов. Возвращает: нужно ли повторить без изменения
/// настроек (узел или ключ не ответили). Ошибок нет.
pub async fn once(ctx: &Ctx) -> bool {
    let on = switched(ctx);
    let unknown = unknown(ctx, &on);
    let mut again = live_vault::warm(ctx).await;
    for id in &on {
        again |= v4_native_ur::warm(ctx, id).await;
    }
    for c in places(ctx).iter().filter(|c| due(c, unknown)) {
        again |= executor(c).await;
    }
    again
}

/// Сверка исполнителя окружения. Возвращает: нужен ли повтор. Ошибок нет.
async fn executor(ctx: &Ctx) -> bool {
    let Some((x, _)) = ctx.exec_info() else { return false };
    let Ok(wallet) = signer::address(ctx) else { return true };
    let out = match ctx.borrower().filter(|_| !ctx.convert) {
        Some((b, _, _)) => flash_onchain::ensure(ctx, b, wallet).await.map(|_| ()),
        None => onchain::ensure(ctx, x, wallet).await.map(|_| ()),
    };
    out.is_err_and(|e| !matches!(e.code, ErrorCode::InvalidAddress | ErrorCode::Internal))
}
