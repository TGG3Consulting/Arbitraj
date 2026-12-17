//! Файл: core/cycle_hooks.rs
//! Что делает: крючки сделки цикла DEX ↔ DEX в области допуска отправки (gateway/cycle_guard.rs scope_with) — вынесено из
//! cycle_deal.rs (файл > 200 строк):
//! - accepted — решение 573 (Я2, К4): первая принятая подача шлёт сигнал «отправка началась» проходу (X > 1; при X = 1
//!   сигнала никто не ждёт — None);
//! - spend — решение 573 (Н22, К1): резерв худшего убытка в дневном лимите пары (day_reserve.rs) — для режима займа и
//!   при X > 1 (при одном кошельке в режиме кошелька резерва нет: проход ждёт итог каждой сделки, поведение как раньше);
//!   и решение 569 (Б5): перед первой подачей сделка цикла записывается в учёт без ожидания коммита (persist::save_nowait;
//!   раньше сделка цикла попадала в базу только при закрытии — после перезапуска посреди сделки её не было вовсе), с
//!   худшим убытком в плане (Я4). Отказ до подачи — запись снимается (discarded).
//!
//! Кто вызывает: core/cycle_deal.rs.
//! От чего зависит: day_reserve.rs, cycle_wallets.rs (multi), day_pair.rs, persist.rs, ledger.rs (KIND), gateway/cycle_guard.rs.
//! Настройки: через day_reserve.rs (risk.max_daily_loss_usd, потолки цены отмены, send.cancel_gas_bump_pct).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rust_decimal::Decimal;
use tokio::sync::oneshot;

use crate::gateway::cycle_guard::SpendIn;
use crate::gateway::errors::GatewayResult;
use crate::settings::read::At;

use super::cycle_plan::CyclePlan;
use super::day_reserve::{self, Bounds};
use super::deal::Deal;
use super::engine::Core;

/// Крючок «принято» для области.
pub type Accepted = Box<dyn Fn() + Send + Sync>;
/// Крючок «перед подачей» для области.
pub type Spend = Box<dyn Fn(&SpendIn) -> GatewayResult<()> + Send + Sync>;

/// Крючки одной сделки.
pub struct Hooks {
    pub accepted: Accepted,
    pub spend: Spend,
    /// Сделка записана в учёт до подачи (снять при отказе).
    pub persisted: Arc<AtomicBool>,
}

/// Оценка худшего убытка по плану (W3): газ котировки × курс натива + комиссия займа, USD-монета сети. Ошибок нет.
pub fn estimate(plan: &CyclePlan) -> Decimal {
    plan.quote.cost_bnb * plan.quote.bnb_usdt + plan.quote.loan_fee_base * plan.quote.base_usdt
}

/// Резерв нужен: режим займа или кошельков больше одного. Ошибок нет.
pub fn reserved(core: &Core, plan: &CyclePlan) -> bool {
    plan.cycle.flash.is_some() || super::cycle_wallets::multi(core, &plan.cycle.venue)
}

/// Что делает: готовит крючки сделки и (если нужен) резерв оценки. Принимает: ядро, план, сделку (уже в учёте памяти),
/// сигнал прохода. Возвращает: Hooks. Ошибки: нет границы худшего убытка, лимит не задан, не помещается.
pub fn prepare(
    core: &Core,
    plan: &CyclePlan,
    deal: &Deal,
    sig: Option<oneshot::Sender<()>>,
) -> Result<Hooks, String> {
    let sig = Mutex::new(sig);
    let accepted: Accepted = Box::new(move || {
        if let Some(tx) = sig.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = tx.send(());
        }
    });
    let reserve = if reserved(core, plan) {
        let v = &plan.cycle.venue;
        let at = At {
            venue: Some(&v.0),
            coin: None,
        };
        let b = Bounds {
            native_usd: plan.quote.bnb_usdt,
            cancel_cap: day_reserve::cancel_cap(core, &v.0)?,
            bump_pct: core
                .inner
                .deps
                .settings
                .decimal("send.cancel_gas_bump_pct", at)
                .unwrap_or_default(),
            fee_usd: plan.quote.loan_fee_base * plan.quote.base_usdt,
        };
        let pair = super::day_pair::of_direction(core, &deal.direction);
        day_reserve::take(core, &deal.id, &pair, estimate(plan))?;
        Some(day_reserve::spend_fn(core, &deal.id, b))
    } else {
        None
    };
    let persisted = Arc::new(AtomicBool::new(false));
    let (flag, c, snap) = (persisted.clone(), core.clone(), deal.clone());
    let spend: Spend = Box::new(move |x: &SpendIn| {
        if let Some(f) = &reserve {
            f(x)?;
        }
        if !flag.swap(true, Ordering::SeqCst) {
            let mut d = snap.clone();
            if let (Some(w), Some(p)) = (day_reserve::held(&c, &d.id), d.plan.as_object_mut()) {
                p.insert(day_reserve::PLAN_FIELD.into(), serde_json::json!(w));
            }
            super::persist::save_nowait(&c.inner.deps.db, super::ledger::KIND, &d.id, &d);
        }
        Ok(())
    });
    Ok(Hooks {
        accepted,
        spend,
        persisted,
    })
}

/// Что делает: сделка цикла ушла из учёта отказом до подачи — запись, сделанная до подачи, снимается. Принимает: ядро,
/// id, признак записи. Ошибок нет.
pub fn discarded(core: &Core, id: &str, persisted: &AtomicBool) {
    if persisted.load(Ordering::SeqCst) {
        super::persist::remove_nowait(&core.inner.deps.db, super::ledger::KIND, id);
    }
}
