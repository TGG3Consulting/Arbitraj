//! Файл: venues/bsc_dex/wallet/approve_ahead.rs
//! Что делает: решение 595 — разрешение Permit2, которое живо сейчас, но истечёт до продажи монеты в пути, продлевается
//! заранее вместе с недостающими (exec/preapprove.rs). Только внутри признака задачи scope(запас): вне его (продажа,
//! симуляция до покупки, котировка) поведение прежнее.
//! - запас — длительность (ожидание до продажи + dex.deadline_s), а не момент: lacking сравнивает срок со СВОИМ
//!   временем блока;
//! - сумма продления — не меньше живой: Permit2.approve перезаписывает сумму, живое большее не урезается;
//! - живая сумма бесконечная, а dex.approve_unlimited = нет — не продлеваем: старая бесконечность истечёт сама, продажа
//!   выдаст точную сумму;
//! - новое разрешение тоже не доживёт до продажи (срок dex.permit2_expiration_s не больше запаса) — не продлеваем, строка
//!   журнала dex.approve_ahead один раз на кошелёк и числа.
//!
//! place: место в очереди кошелька без чтений под ним — «следующий nonce» снят до сборки и под местом тот же, значит
//! никто из наших не отправлял и собранное верно; сменился — место отпущено, сборка заново один раз; сменился снова —
//! ничего не шлём, продажа сделает сама. Транзакция мимо бота не видна (как и раньше).
//! Кто вызывает: wallet/approve.rs (renew), exec/preapprove.rs (scope, place).
//! От чего зависит: wallet/{approve, nonce}.rs, ctx.rs, tokio (task_local).
//! Настройки: через вызывающих — dex.permit2_expiration_s, dex.deadline_s, dex.approve_unlimited.

use std::cell::Cell;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{LazyLock, Mutex};

use alloy_primitives::aliases::U160;
use alloy_primitives::{Address, U256};

use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::approve::{Approval, Read};
use super::nonce::{Nonces, Slot};

tokio::task_local! {
    /// Запас, с, и отметка «продлевать бесполезно».
    static AHEAD: (u64, Cell<bool>);
}

/// Последние записанные числа «бесполезно» по кошельку: (запас, срок).
static TOLD: LazyLock<Mutex<HashMap<Address, (u64, u64)>>> = LazyLock::new(Default::default);

/// Что делает: работа с признаком «разрешения заранее» (шапка). Принимает: запас, с (0 — признак без действия), работу.
/// Возвращает: её итог и было ли разрешение, которое продлевать бесполезно. Ошибок нет.
pub async fn scope<F: Future>(margin_s: u64, work: F) -> (F::Output, bool) {
    AHEAD
        .scope((margin_s, Cell::new(false)), async move {
            let out = work.await;
            (out, AHEAD.with(|a| a.1.get()))
        })
        .await
}

/// Что делает: сумма продления живого разрешения Permit2 (его суммы хватает, срок не вышел). Принимает: прочитанное,
/// время блока, dex.approve_unlimited, срок нового разрешения (время блока + dex.permit2_expiration_s). Возвращает:
/// сумму — продлить; None — вне признака, доживёт или продлевать не нужно (шапка). Ошибок нет.
pub fn renew(r: &Read, now: u64, unlimited: bool, fresh: u64) -> Option<U256> {
    AHEAD
        .try_with(|(margin, futile)| {
            let sale = now.saturating_add(*margin);
            if r.expiration > sale || (!unlimited && r.permit2 == U256::from(U160::MAX)) {
                return None;
            }
            if fresh <= sale {
                futile.set(true);
                return None;
            }
            Some(r.permit2)
        })
        .ok()
        .flatten()
}

/// Что делает: строка журнала «продлевать бесполезно» — один раз на кошелёк, пока числа не сменились. Принимает:
/// окружение, кошелёк, запас и dex.permit2_expiration_s, с. Ошибок нет.
pub async fn futile(ctx: &Ctx, wallet: Address, margin_s: u64, exp_s: u64) {
    let now = (margin_s, exp_s);
    let old = TOLD.lock().unwrap_or_else(|p| p.into_inner()).insert(wallet, now);
    if old == Some(now) {
        return;
    }
    let text = format!(
        "разрешение Permit2 кошелька {wallet} истечёт до продажи, заранее не продлевается: новое (dex.permit2_expiration_s \
         {exp_s} с) не переживёт ожидание с запасом {margin_s} с — его выдаст продажа"
    );
    ctx.log(Level::Info, "dex.approve_ahead", text, None).await;
}

/// Что делает: разрешения и место в очереди, под которым они верны (шапка). Принимает: окружение, очередь, ID сделки,
/// сборку (пусто — отправлять нечего). Возвращает: место и разрешения; None — отправлять нечего или кошелёк отправлял за
/// время обеих сборок. Ошибки: сборки; очереди (Nonces::acquire_as).
pub async fn place<B, F>(
    ctx: &Ctx,
    nonces: &Nonces,
    deal: &str,
    mut build: B,
) -> GatewayResult<Option<(Slot, Vec<Approval>)>>
where
    B: FnMut() -> F,
    F: Future<Output = GatewayResult<Vec<Approval>>>,
{
    let (_, next) = nonces.shared();
    for _ in 0..2 {
        let before = *next.lock().unwrap_or_else(|p| p.into_inner());
        let approvals = build().await?;
        if approvals.is_empty() {
            return Ok(None);
        }
        let slot = nonces.acquire_as(ctx, "approve заранее", deal).await?;
        if slot.next_hint() == before {
            return Ok(Some((slot, approvals)));
        }
    }
    Ok(None)
}
