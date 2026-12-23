//! Файл: venues/bsc_dex/exec/native_warm.rs
//! Что делает: решение 584 (критик, Д4) — фоновые сверки с узлом, которые нужны нативному пути Uniswap V4 / Infinity, чтобы
//! перед ордером не было ни одного нового запроса:
//! - код Universal Router каждой DEX с dex.v4_native_exec = да (pools/v4_native_ur.rs warm);
//! - исполнитель v7 каждого кошелька площадки и исполнитель его заёмщика (exec/executor/onchain.rs, exec/flash/onchain.rs
//!   ensure — код фронта, движка, модуля, владелец, обёртка).
//!
//! Идёт при старте подписки и при каждом изменении настроек или кошельков (новый адрес роутера, исполнителя, заёмщика);
//! сверенное не перечитывается. Не готово — нативный путь закрыт с причиной (pools/v4_native_gate.rs,
//! exec/executor/pool_gate_native.rs), сделка не ждёт. Нет ни DEX с включателем, ни исполнителя v7 — запросов нет.
//! Узел или хранилище ключей не ответили — повтор через venue.ws_reconnect_pause_ms (не задана — при следующем изменении);
//! отказ по существу (код не тот, владелец не кошелёк) — до следующего изменения.
//! Кто вызывает: resubscribe.rs (subscribe_locked — задача подписки), place_pools.rs (enter — режим П, решение 579), тесты (once).
//! От чего зависит: pools/{v4_native_ur, v4_native_stamp}.rs, exec/{executor, flash}/onchain.rs, wallet/signer.rs,
//! settings/accounts.
//! Настройки: venue.ws_reconnect_pause_ms, dex.executor_deploy_version [площадка], dex.v4_native_exec [DEX] — чтение.

use std::time::Duration;

use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use crate::gateway::errors::ErrorCode;

use super::super::ctx::Ctx;
use super::super::pools::{v4_native_stamp, v4_native_ur};
use super::super::wallet::signer;
use super::executor::code::{self, Version};
use super::executor::onchain;
use super::flash::onchain as flash_onchain;

/// Что делает: цикл прогрева до закрытия рассылки настроек. Принимает: окружение площадки. Ошибок нет.
pub async fn run(ctx: Ctx) {
    let mut changes = ctx.settings.subscribe();
    let mut wallets = ctx.settings.accounts().subscribe();
    loop {
        let again = once(&ctx).await;
        let pause = ctx.int("venue.ws_reconnect_pause_ms").ok().filter(|_| again);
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

/// Что делает: один проход сверок (см. шапку); сверенное — без запросов. Возвращает: нужно ли повторить без изменения
/// настроек (узел или ключ не ответили). Ошибок нет.
pub async fn once(ctx: &Ctx) -> bool {
    let on = v4_native_stamp::switched_ids(ctx);
    let mut again = false;
    for id in on.split(',').filter(|s| !s.is_empty()) {
        again |= v4_native_ur::warm(ctx, id).await;
    }
    // Версия адреса ещё не сверена: читать, только если на площадке ждут v7 (иначе живая площадка — как раньше).
    let unknown = !on.is_empty() || code::deploy_version(ctx) == Ok(Version::V7);
    for w in ctx.settings.accounts().wallets() {
        let mut c = ctx.with_account(&w.id);
        again |= executor(&c, unknown).await;
        // У кошелька с заёмщиком exec_info — исполнитель заёмщика; собственный — окружение обмена выручки (convert).
        if c.borrower().is_some() {
            c.convert = true;
            again |= executor(&c, unknown).await;
        }
    }
    again
}

/// Сверка исполнителя окружения, если он v7 (или ещё не сверен и `unknown`) и не сверен в этом процессе. Возвращает: нужен ли
/// повтор. Ошибок нет.
async fn executor(ctx: &Ctx, unknown: bool) -> bool {
    let Some((x, v)) = ctx.exec_info() else { return false };
    if !(v == Some(Version::V7) || (v.is_none() && unknown)) || onchain::ready_v7(ctx) {
        return false;
    }
    let Ok(wallet) = signer::address(ctx) else { return true };
    let out = match ctx.borrower().filter(|_| !ctx.convert) {
        Some((b, _, _)) => flash_onchain::ensure(ctx, b, wallet).await.map(|_| ()),
        None => onchain::ensure(ctx, x, wallet).await.map(|_| ()),
    };
    out.is_err_and(|e| !matches!(e.code, ErrorCode::InvalidAddress | ErrorCode::Internal))
}
