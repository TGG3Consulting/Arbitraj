//! Файл: core/cycle_hooks.rs
//! Что делает: крючки сделки цикла DEX ↔ DEX в области допуска отправки (gateway/cycle_guard.rs scope_with) — вынесено из
//! cycle_deal.rs (файл > 200 строк):
//! - accepted — решение 573 (Я2, К4): первая принятая подача шлёт сигнал «отправка началась» проходу (X > 1; при X = 1
//!   сигнала никто не ждёт — None);
//! - spend — решение 573 (Н22, К1): резерв худшего убытка в дневном лимите пары (day_reserve.rs) — для режима займа и
//!   при X > 1 (при одном кошельке в режиме кошелька резерва нет: проход ждёт итог каждой сделки, поведение как раньше);
//!   и решение 569 (Б5): перед первой подачей сделка цикла записывается в учёт без ожидания коммита (persist::save_nowait;
//!   раньше сделка цикла попадала в базу только при закрытии — после перезапуска посреди сделки её не было вовсе), с
//!   худшим убытком в плане (Я4). Отказ до подачи — запись снимается (discarded). Суд Р5: тело записи готовится в
//!   prepare до вызова адаптера, в крючке — только постановка задания в очередь писателя (каждая подача — заново, с
//!   текущим резервом, вписываемым в потоке писателя).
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

use super::cycle_plan::CyclePlan;
use super::day_reserve;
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
        let fee = plan.quote.loan_fee_base * plan.quote.base_usdt;
        let b = day_reserve::bounds(core, &plan.cycle.venue.0, plan.quote.bnb_usdt, fee)?;
        let pair = super::day_pair::of_direction(core, &deal.direction);
        day_reserve::take(core, &deal.id, &pair, estimate(plan))?;
        Some(day_reserve::spend_fn(core, &deal.id, b))
    } else {
        None
    };
    // Суд Р5: тело записи сделки готовится здесь, ДО вызова адаптера (до подписи); в крючке — только постановка
    // задания в очередь писателя, худший убыток вписывается в тело уже в потоке писателя (patch).
    let base: Arc<str> = serde_json::to_string(deal).unwrap_or_default().into();
    let id: Arc<str> = deal.id.as_str().into();
    let persisted = Arc::new(AtomicBool::new(false));
    let (flag, c) = (persisted.clone(), core.clone());
    let spend: Spend = Box::new(move |x: &SpendIn| {
        if let Some(f) = &reserve {
            f(x)?;
        }
        flag.store(true, Ordering::SeqCst);
        let (c2, id2, base2) = (c.clone(), id.clone(), base.clone());
        let make = move || patch(&c2, &id2, &base2);
        super::persist::save_body_nowait(&c.inner.deps.db, super::ledger::KIND, id.clone(), make);
        Ok(())
    });
    Ok(Hooks {
        accepted,
        spend,
        persisted,
    })
}

/// Что делает: суд по review-3 (небл., Я4 у обмена выручки) — резерв обмена переживает перезапуск: оценка резерва
/// (worst_loss_usd) — в план сделки обмена ДО ledger::save, а каждая точная сумма крючка spend — в запись тела очередью
/// писателя (как у цикла, patch). Резерва нет (один кошелёк в режиме кошелька) — крючок как есть. Принимает: ядро,
/// сделку обмена, крючок резерва. Возвращает: крючок. Ошибок нет.
pub fn persisted(core: &Core, deal: &mut super::deal::Deal, f: Spend) -> Spend {
    let Some(w) = day_reserve::held(core, &deal.id) else { return f };
    if let Some(p) = deal.plan.as_object_mut() {
        p.insert(day_reserve::PLAN_FIELD.into(), serde_json::json!(w));
    }
    let base: Arc<str> = serde_json::to_string(&*deal).unwrap_or_default().into();
    let (id, c): (Arc<str>, Core) = (deal.id.as_str().into(), core.clone());
    Box::new(move |x: &SpendIn| {
        f(x)?;
        let (c2, id2, base2) = (c.clone(), id.clone(), base.clone());
        super::persist::save_body_nowait(&c.inner.deps.db, super::ledger::KIND, id.clone(), move || patch(&c2, &id2, &base2));
        Ok(())
    })
}

/// Что делает: тело записи сделки с текущим резервом худшего убытка в плане (Я4) — в потоке писателя файла учёта.
/// Принимает: ядро, id, готовое тело. Возвращает: тело. Ошибок нет (не разобрано — тело как есть).
fn patch(core: &Core, id: &str, base: &str) -> String {
    let (Some(w), Ok(mut v)) = (day_reserve::held(core, id), serde_json::from_str::<serde_json::Value>(base)) else {
        return base.to_string();
    };
    if let Some(p) = v.get_mut("plan").and_then(|p| p.as_object_mut()) {
        p.insert(day_reserve::PLAN_FIELD.into(), serde_json::json!(w));
    }
    v.to_string()
}

/// Что делает: сделка цикла ушла из учёта отказом до подачи — запись, сделанная до подачи, снимается. Принимает: ядро,
/// id, признак записи. Ошибок нет.
pub fn discarded(core: &Core, id: &str, persisted: &AtomicBool) {
    if persisted.load(Ordering::SeqCst) {
        super::persist::remove_nowait(&core.inner.deps.db, super::ledger::KIND, id);
    }
}
