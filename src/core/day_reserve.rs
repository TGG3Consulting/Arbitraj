//! Файл: core/day_reserve.rs
//! Что делает: решение 573 (Н22, Я4, Я5, К1, К2, Л1, Л3) — резерв худшего убытка сделок «DEX ↔ DEX» в дневном лимите пары
//! (risk.max_daily_loss_usd пары dex_dex@сеть; пара — направление, сумма по кошелькам): единственный владелец, память
//! под замком, ключ — id сделки. Перерасхода лимита нет при любом числе сделок в полёте:
//! 1. take (W3, до запуска задачи сделки): оценка по плану (газ котировки × курс натива + комиссия займа); убыток дня +
//!    резервы + оценка > лимита → отказ «не помещается в остаток дневного лимита»;
//! 2. spend (крючок gateway/cycle_guard.rs перед первой подачей КАЖДОЙ подписанной транзакции сделки): точная сумма —
//!    tip = сумма чаевых + потолок × газ их перевода; газ = max(base_need − tip − value + extra_payment, потолок × лимит)
//!    (вторая ветка — бандл: base_need = 0); отмена = лимит × потолок цены отмены + плата L1 (отмена — пустой перевод
//!    себе: её лимит по eth_estimateGas с тем же запасом не больше лимита исходной, её плата L1 не больше платы
//!    исходной, send/cancel.rs); худший = (max(газ, отмена) + tip) × курс натива; резерв сделки = max(оценка,
//!    Σ худших по транзакциям + комиссия займа); не помещается → Err без tx → Refused до подачи (ничего не подано);
//! 3. free — защитником по исходу (после ledger::finish убыток уже в итоге дня; отказ — без убытка);
//! 4. restore (Я4) — при загрузке учёта открытые сделки пары кладут резерв из плана (worst_loss_usd) до выяснения;
//!    снятие ленивое: запись, чья сделка закрыта или ушла из учёта, при подсчёте отбрасывается.
//! Потолок цены отмены (К2): dex.gas_mode = legacy — send.exit_gas_cap_gwei, не задана — send.cancel_max_gas_gwei; тип 2
//! — send.cancel_max_gas_gwei; не ниже потолка исходной × (1 + send.cancel_gas_bump_pct / 100) (первая отмена дороже
//! исходной); нет ни одной — сделка не отправляется с причиной.
//! Кто вызывает: core/cycle_watch.rs (через cycle_wallets.rs: take, free), core/cycle_deal.rs (spend_fn), core/ledger_load.rs
//! (restore).
//! От чего зависит: day_pair.rs (max, of_direction), day_view.rs (LimitView), risk (итог дня пары), gateway/cycle_guard.rs
//! (SpendIn), settings.
//! Настройки: risk.max_daily_loss_usd [пара], dex.gas_mode, send.exit_gas_cap_gwei, send.cancel_max_gas_gwei,
//! send.cancel_gas_bump_pct [площадка DEX].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::gateway::cycle_guard::SpendIn;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::settings::read::At;

use super::engine::{Core, lk};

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
    let mut m = core
        .inner
        .cycles
        .reserve
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner());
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
    core.inner
        .cycles
        .reserve
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(deal.to_string(), e);
    Ok(())
}

/// Что делает: снять резерв сделки (по исходу). Принимает: ядро, id сделки. Ошибок нет.
pub fn free(core: &Core, deal: &str) {
    core.inner
        .cycles
        .reserve
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(deal);
}

/// Резерв сделки сейчас (план, тесты). Принимает: ядро, id. Возвращает: None — нет резерва. Ошибок нет.
pub fn held(core: &Core, deal: &str) -> Option<Decimal> {
    core.inner
        .cycles
        .reserve
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(deal)
        .map(Entry::value)
}

/// Что делает: потолок цены отмены, wei (К2, см. шапку). Принимает: ядро, площадку. Ошибки: не задано ни одной.
pub fn cancel_cap(core: &Core, venue: &str) -> Result<U256, String> {
    let s = &core.inner.deps.settings;
    let at = At {
        venue: Some(venue),
        coin: None,
    };
    let legacy = s.text("dex.gas_mode", at).is_ok_and(|m| m == "legacy");
    let gwei = legacy
        .then(|| s.decimal("send.exit_gas_cap_gwei", at).ok())
        .flatten()
        .or_else(|| s.decimal("send.cancel_max_gas_gwei", at).ok())
        .ok_or(
            "нет границы худшего убытка: не задан потолок цены отмены (send.cancel_max_gas_gwei)",
        )?;
    wei(gwei * Decimal::from(1_000_000_000u64))
}

/// Десятичное wei → U256. Ошибки: отрицательное / не целое после округления вверх не помещается.
fn wei(x: Decimal) -> Result<U256, String> {
    let n = x.ceil().to_string();
    U256::from_str_radix(&n, 10).map_err(|e| format!("сумма {x} wei не помещается: {e}"))
}

/// Ограничения пересчёта точной суммы, известные при W3.
#[derive(Clone)]
pub struct Bounds {
    /// Курс натива сети в USD-монете сети (котировка плана).
    pub native_usd: Decimal,
    /// Потолок цены отмены, wei (cancel_cap).
    pub cancel_cap: U256,
    /// Надбавка цены отмены, % (send.cancel_gas_bump_pct; не задана — 0).
    pub bump_pct: Decimal,
    /// Комиссия займа, USD-монета сети (0 — режим кошелька).
    pub fee_usd: Decimal,
}

/// Что делает: худший убыток одной транзакции, USD-монета сети (формула шапки п. 2). Принимает: значения адаптера,
/// ограничения. Ошибок нет.
pub fn worst(x: &SpendIn, b: &Bounds) -> Decimal {
    let tip = x.tip_cost.map_or(U256::ZERO, |(a, g)| {
        a.saturating_add(x.cap.saturating_mul(U256::from(g)))
    });
    let gas_cap = x.cap.saturating_mul(U256::from(x.gas));
    let by_need = x
        .base_need
        .saturating_sub(tip)
        .saturating_sub(x.value)
        .saturating_add(x.extra_payment);
    let gas = by_need.max(gas_cap);
    // Плата L1 исходной: base_need − (value + потолок × газ + tip) (0 у сетей без L1 и у бандла).
    let l1 = x
        .base_need
        .saturating_sub(x.value.saturating_add(gas_cap).saturating_add(tip));
    let bump = Decimal::ONE + b.bump_pct / Decimal::ONE_HUNDRED;
    let bumped = dec(x.cap)
        .checked_mul(bump)
        .and_then(|w| wei(w).ok())
        .unwrap_or(U256::MAX);
    let price = b.cancel_cap.max(bumped);
    let cancel = price.saturating_mul(U256::from(x.gas)).saturating_add(l1);
    let total = gas.max(cancel).saturating_add(tip);
    let native = dec(total).checked_div(Decimal::from(1_000_000_000_000_000_000u64));
    native
        .and_then(|n| n.checked_mul(b.native_usd))
        .unwrap_or(Decimal::MAX)
}

/// U256 → Decimal (насыщение на пределе Decimal — сумма заведомо больше любого лимита). Ошибок нет.
fn dec(x: U256) -> Decimal {
    x.to_string().parse().unwrap_or(Decimal::MAX)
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
        let mut m = core
            .inner
            .cycles
            .reserve
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some(e) = m.get(&*deal).cloned() else {
            return Ok(());
        };
        let mut next = e.clone();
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
        core.inner
            .cycles
            .reserve
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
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
    core.inner
        .cycles
        .reserve
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(d.id.clone(), e);
}
