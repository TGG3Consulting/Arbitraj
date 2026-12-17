//! Файл: core/day_reserve.rs
//! Что делает: решение 573 (Н22, Я4, Я5, К1) — резерв худшего убытка сделок «DEX ↔ DEX» в дневном лимите пары
//! (risk.max_daily_loss_usd пары dex_dex@сеть — направление, сумма по кошелькам); единственный владелец, память под
//! замком, ключ — id сделки. Перерасхода лимита нет при любом числе сделок в полёте:
//! 1. take (до первой подачи): оценка по плану (газ котировки × курс натива + комиссия займа); убыток дня + резервы +
//!    оценка > лимита → отказ «не помещается в остаток дневного лимита»;
//! 2. spend_fn — крючок gateway/cycle_guard.rs перед первой подачей КАЖДОЙ подписанной транзакции: резерв сделки =
//!    max(оценка, Σ худших по транзакциям + комиссия займа) (формула — day_reserve_math.rs); не помещается → Err без tx
//!    → Refused до подачи;
//! 3. free — по исходу (после ledger::finish убыток уже в итоге дня); 4. restore (Я4) — при загрузке учёта сделка в
//!    выяснении держит резерв из плана (worst_loss_usd); снятие ленивое (закрытые и ушедшие из учёта отбрасываются).
//!
//! Кто вызывает: core/cycle_hooks.rs (take, spend_fn, held), core/cycle_deal.rs (free), core/ledger_load.rs (restore).
//! От чего зависит: day_pair.rs (max, of_direction), day_view.rs (LimitView), day_reserve_math.rs, restart_resolve.rs.
//! Настройки: risk.max_daily_loss_usd [пара]; через day_reserve_math.rs — потолки цены отмены.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rust_decimal::Decimal;

use crate::gateway::cycle_guard::SpendIn;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::engine::{Core, lk};

pub use super::day_reserve_math::{Bounds, bounds, cancel_cap, worst};

/// Резерв одной сделки.
#[derive(Debug, Clone, Default)]
struct Entry {
    pair: String,
    estimate: Decimal,
    exact: Decimal,
    fee: Decimal,
}

impl Entry {
    fn value(&self) -> Decimal {
        if self.exact.is_zero() {
            self.estimate
        } else {
            self.estimate.max(self.exact + self.fee)
        }
    }
}

/// Память резервов: id сделки → резерв.
#[derive(Default)]
pub struct Reserves(Mutex<HashMap<String, Entry>>);

/// Поле плана сделки: худший убыток, USD-монета сети (Я4).
pub const PLAN_FIELD: &str = "worst_loss_usd";

/// Причина отказа «не помещается».
pub const NO_ROOM: &str = "не помещается в остаток дневного лимита";

/// Что делает: остаток лимита пары за вычетом убытка дня и резервов (без резерва сделки `skip`). Принимает: ядро, пару,
/// сделку-исключение. Ошибки: лимит пары не задан (risk.max_daily_loss_usd).
fn room(core: &Core, pair: &str, skip: &str) -> Result<Decimal, String> {
    let max = super::day_pair::max(core, pair).map_err(|e| e.message)?;
    let loss = {
        let r = lk(&core.inner.risk);
        r.day.pairs.get(pair).map_or(Decimal::ZERO, |x| {
            let l = super::day_view::LimitView::of(
                max,
                x.limit_reset.as_ref(),
                r.day.date,
                x.result_usd,
            );
            l.loss_usd
        })
    };
    let deals = lk(&core.inner.deals);
    let mut m = lk(&core.inner.cycles.reserve.0);
    m.retain(|id, _| {
        deals
            .get(id)
            .is_some_and(|d| d.is_open() || super::restart_resolve::resolving(id))
    });
    let held: Decimal = m
        .iter()
        .filter(|(id, e)| e.pair == pair && id.as_str() != skip)
        .map(|(_, e)| e.value())
        .sum();
    Ok(max - loss - held)
}

/// Что делает: суд Р4 — при X > 1 кошельках или в режиме займа дневной лимит пары обязателен (резерв худшего убытка
/// без него не считается): не задан — понятная причина вместо ошибки чтения. Принимает: ядро, пару. Ошибки: причина.
pub fn required(core: &Core, pair: &str) -> Result<(), String> {
    super::day_pair::max(core, pair).map(|_| ()).map_err(|_| {
        format!(
            "не задан risk.max_daily_loss_usd пары {} — при нескольких кошельках DEX ↔ DEX или в режиме займа дневной \
             лимит обязателен (решение 573: резерв худшего убытка сделок в полёте)",
            super::day_pair::label(pair)
        )
    })
}

/// Что делает: W3 — резерв оценки сделки до запуска. Принимает: ядро, id сделки, пару, оценку (USD-монета сети).
/// Ошибки: лимит не задан; не помещается (NO_ROOM).
pub fn take(core: &Core, deal: &str, pair: &str, estimate: Decimal) -> Result<(), String> {
    let left = room(core, pair, deal)?;
    if estimate > left {
        return Err(format!(
            "{NO_ROOM}: худший убыток ≈ {} при остатке {}",
            estimate.round_dp(4),
            left.round_dp(4)
        ));
    }
    let e = Entry {
        pair: pair.to_string(),
        estimate,
        ..Default::default()
    };
    lk(&core.inner.cycles.reserve.0)
        .insert(deal.to_string(), e);
    Ok(())
}

/// Что делает: снять резерв сделки (по исходу). Принимает: ядро, id сделки. Ошибок нет.
pub fn free(core: &Core, deal: &str) {
    lk(&core.inner.cycles.reserve.0)
        .remove(deal);
}

/// Резерв сделки сейчас (план, тесты). Принимает: ядро, id. Возвращает: None — нет резерва. Ошибок нет.
pub fn held(core: &Core, deal: &str) -> Option<Decimal> {
    lk(&core.inner.cycles.reserve.0)
        .get(deal)
        .map(Entry::value)
}


/// Что делает: замыкание крючка spend сделки: поднимает резерв до точной суммы или отказывает (см. шапку).
/// Принимает: ядро, id сделки, ограничения. Возвращает: замыкание для cycle_guard::scope_with. Ошибок нет.
pub fn spend_fn(
    core: &Core,
    deal: &str,
    b: Bounds,
) -> impl Fn(&SpendIn) -> GatewayResult<()> + Send + Sync + 'static {
    let (core, deal) = (core.clone(), Arc::<str>::from(deal));
    move |x: &SpendIn| {
        let add = worst(x, &b);
        let m = lk(&core.inner.cycles.reserve.0);
        let Some(mut next) = m.get(&*deal).cloned() else {
            return Ok(());
        };
        next.exact += add;
        next.fee = b.fee_usd;
        drop(m);
        let left = room(&core, &next.pair, &deal).map_err(|w| refuse(&core, &next.pair, w))?;
        if next.value() > left {
            let why = format!(
                "{NO_ROOM}: точная сумма худшего убытка ≈ {} при остатке {}",
                next.value().round_dp(4),
                left.round_dp(4)
            );
            return Err(refuse(&core, &next.pair, why));
        }
        lk(&core.inner.cycles.reserve.0)
            .insert(deal.to_string(), next);
        Ok(())
    }
}

fn refuse(core: &Core, pair: &str, why: String) -> GatewayError {
    let v = super::day_pair::venue_or_dex(core, pair).map(crate::core::types::VenueId);
    GatewayError::new(ErrorCode::NotConfigured, v, why)
}

/// Что делает: Я4 — после загрузки учёта: открытая сделка с худшим убытком в плане держит резерв до выяснения исхода.
/// Принимает: ядро, сделку. Ошибок нет.
pub fn restore(core: &Core, d: &super::deal::Deal) {
    let Some(w) = d
        .plan
        .get(PLAN_FIELD)
        .and_then(|v| serde_json::from_value::<Decimal>(v.clone()).ok())
    else {
        return;
    };
    let pair = super::day_pair::of_direction(core, &d.direction);
    let e = Entry {
        pair,
        estimate: w,
        ..Default::default()
    };
    lk(&core.inner.cycles.reserve.0)
        .insert(d.id.clone(), e);
}
