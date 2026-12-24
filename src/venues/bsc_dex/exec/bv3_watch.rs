//! Файл: venues/bsc_dex/exec/bv3_watch.rs
//! Что делает: решение 617 — событие владельцу, когда с хранилища Balancer V3 сняли паузу (на 24.12.2026 оно на паузе во всех
//! сетях бота): торговля его пулами после этого начинается сама — паузу бот читает при каждом чтении пула
//! (pools/load_balancer_v3.rs), класс шага открывает запись, привязанная к коду хранилища (exec/executor/live_vault.rs).
//! Раз в hooks.recheck_interval_s — isVaultPaused() каждого хранилища (dex.vault DEX вида balancer_v3 своей площадки); прошлое
//! состояние — в базе (venue_state), поэтому снятие за время простоя бота тоже видно. Первое наблюдение — без события.
//! Поставили на паузу — строка журнала. Событие не ушло (канала ещё нет) — состояние не меняется, повтор в следующий раз.
//! Нет DEX вида balancer_v3 — запросов нет.
//! Кто вызывает: mod.rs (watch_settings — run).
//! От чего зависит: node/{call, head_stall_send}.rs, pools/{families, abi_balancer_v3}.rs, storage/venue_state.rs, settings_wait.rs.
//! Настройки: hooks.recheck_interval_s (вся система), dex.vault [DEX] — чтение.

use std::collections::BTreeSet;
use std::time::Duration;

use alloy_primitives::Address;

use crate::gateway::urgency::{Urgency, scope};
use crate::settings::read::At;
use crate::storage::journal::Level;
use crate::storage::venue_state;

use super::super::ctx::Ctx;
use super::super::node::call;
use super::super::parts::Parts;
use super::super::pools::abi_balancer_v3::IBalancerV3Vault;
use super::super::pools::families::{self, Proto};
use super::super::settings_wait;

/// Код события владельцу.
pub const OPENED: &str = "dex.balancer_unpaused";
const KIND: &str = "bv3_pause";

/// Что делать по прошлому и новому состоянию паузы.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Ничего нового.
    Same,
    /// Запомнить без события (первое наблюдение).
    First,
    /// Паузу сняли — событие.
    Opened,
    /// Поставили на паузу — журнал.
    Closed,
}

/// Правило (чистое). Принимает: сохранённое («1» — пауза; None — не было), пауза сейчас. Ошибок нет.
pub fn step(was: Option<&str>, paused: bool) -> Step {
    match (was, paused) {
        (None, _) => Step::First,
        (Some("1"), false) => Step::Opened,
        (Some("1"), true) => Step::Same,
        (Some(_), true) => Step::Closed,
        (Some(_), false) => Step::Same,
    }
}

/// Задача до конца процесса. Ошибок нет: узел не ответил — следующий раз.
pub async fn run(p: Parts) {
    let mut changes = p.ctx.watch(vec!["dex.".into()]);
    loop {
        if vaults(&p.ctx).is_empty() {
            if changes.next_batch().await.is_none() {
                return;
            }
            continue;
        }
        let read = || p.ctx.settings.integer("hooks.recheck_interval_s", At::default());
        let Some(s) = settings_wait::until_ok(&p.ctx, "Пауза Balancer V3", "dex.check", read).await else { return };
        for v in vaults(&p.ctx) {
            scope(Urgency::Background, one(&p, v)).await;
        }
        tokio::time::sleep(Duration::from_secs(s)).await;
    }
}

/// Хранилища DEX вида balancer_v3 своей площадки. Ошибок нет.
fn vaults(ctx: &Ctx) -> BTreeSet<Address> {
    let mine = families::all(ctx).into_iter().filter(|f| f.proto == Proto::BalancerV3);
    mine.filter_map(|f| ctx.dex_addr("dex.vault", f.id).ok()).collect()
}

async fn one(p: &Parts, vault: Address) {
    let (ctx, id) = (&p.ctx, format!("{vault:#x}"));
    let Ok(paused) = call::view(ctx, vault, &IBalancerV3Vault::isVaultPausedCall {}, "latest").await else { return };
    let Ok(was) = venue_state::load(ctx.journal.db(), ctx.place.id, KIND, &id).await else { return };
    match step(was.as_deref(), paused) {
        Step::Same => return,
        Step::First => {}
        Step::Closed => {
            ctx.log(Level::Warn, "dex.pool", format!("Balancer V3: хранилище {id} поставлено на паузу — его пулы не торгуются"), None).await;
        }
        Step::Opened => {
            let text = format!(
                "Balancer V3 ({}): с хранилища {id} сняли паузу — пулы, не остановленные отдельно, начнут торговаться сами после \
                 проб. Не нужно — dex.pool_enabled = нет у DEX вида balancer_v3",
                ctx.net_label()
            );
            if !p.heads.stall.notice(ctx, OPENED, text).await {
                return;
            }
        }
    }
    if let Err(e) = venue_state::save(ctx.journal.db(), ctx.place.id, KIND, &id, u8::from(paused).to_string()).await {
        ctx.log(Level::Warn, "dex.pool", format!("Пауза Balancer V3 не сохранена: {e}"), None).await;
    }
}
