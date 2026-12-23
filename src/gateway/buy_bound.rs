//! Файл: gateway/buy_bound.rs
//! Что делает: решение 591 (меняет 381) — признак задачи «покупка DEX с границей по порогу прибыли»: числа плана, по
//! которым адаптер DEX ставит минимум выхода, и сумма этого минимума для чаевых. Образец — gateway/tip_budget.rs.
//! Признак есть только у покупки DEX с продажей на бирже при заданной exec.dex_buy_bound_max_pct; действует только для
//! запроса той же сделки, контракта, количества и стороны Buy. Признака нет — всё как до решения 591.
//! Обозначения: q — монет, p0 — средняя плана, W — граница цены, R — выручка, S — монет к продаже, A — приход на B,
//! ρ — единиц B на единицу A, u — одна минимальная единица перевода (у одинаковых единиц — 0), s — шаг пары B,
//! K — затраты в монете сделки, C₀ — остальные затраты, U — вход USDT, T(U) = max(T_usd, t·U).
//! При недоборе продаётся не меньше S(x) = вниз_до_шага(A − ρ(q − x) − u) и не хуже средней цены плана R / S, поэтому
//! наименьший выход, при котором прибыль ещё не ниже порогов:
//!   S_need = вверх_до_шага((T(U) + U + C₀ + K·W)·S / R); q_min = q − (A − u − S_need) / ρ.
//! (T(U) + U + C₀ + K·W) ≤ R → q_min не больше q: при x = q это сам план.
//! Кто вызывает: core/buy_bound*.rs и core/executor.rs (ставят признак), exec/leg_min.rs, exec/verify_gate.rs,
//! exec/quoter_refetch_check.rs, exec/ur_short.rs, exec/executor/remeasure_bare.rs, kyberswap/trade_prep.rs (читают),
//! gateway/tip_budget.rs (after_buy).
//! От чего зависит: core/types (TradeRequest), gateway/errors.rs. Запросов, замков и await нет.
//! Настройки: через core/buy_bound_read.rs — exec.dex_buy_bound_max_pct.

use std::cell::Cell;
use std::future::Future;

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::{Side, TradeRequest};

use super::errors::{ErrorCode, GatewayError};

/// Числа плана (см. шапку): fixed — C₀, coin — K, per_a — ρ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Model {
    pub qty: Decimal,
    pub avg: Decimal,
    pub bound: Decimal,
    pub proceeds: Decimal,
    pub sell_qty: Decimal,
    pub arrive: Decimal,
    pub per_a: Decimal,
    pub unit: Decimal,
    pub step: Decimal,
    pub coin: Decimal,
    pub fixed: Decimal,
    pub min_usd: Decimal,
    pub min_pct: Decimal,
}

impl Model {
    /// Порог прибыли T(U) на вложенное `paid`. None — не помещается в число.
    pub fn floor(&self, paid: Decimal) -> Option<Decimal> {
        let pct = paid
            .checked_mul(self.min_pct)?
            .checked_div(Decimal::ONE_HUNDRED)?;
        Some(self.min_usd.max(pct))
    }

    /// Наименьший выход монет, при котором прибыль на входе `paid` не ниже порогов (до округления в wei, не меньше 0).
    /// None — число не помещается, выручки, шага или единиц нет.
    pub fn q_min(&self, paid: Decimal) -> Option<Decimal> {
        if self.step <= Decimal::ZERO {
            return None;
        }
        let need = self
            .floor(paid)?
            .checked_add(paid)?
            .checked_add(self.fixed)?
            .checked_add(self.coin.checked_mul(self.bound)?)?;
        let lots = need
            .checked_mul(self.sell_qty)?
            .checked_div(self.proceeds)?
            .checked_div(self.step)?
            .ceil();
        let mut sell = lots.checked_mul(self.step)?;
        // Деление могло округлить вниз ровно на границу шага — проверка умножением.
        if sell.checked_mul(self.proceeds)? < need.checked_mul(self.sell_qty)? {
            sell = sell.checked_add(self.step)?;
        }
        let spare = self.arrive.checked_sub(self.unit)?.checked_sub(sell)?;
        let out = self.qty.checked_sub(spare.checked_div(self.per_a)?)?;
        let fits = need <= self.proceeds;
        let out = if fits { out.min(self.qty) } else { out };
        Some(out.max(Decimal::ZERO))
    }

    /// Прибыль снизу при полученных `coins` монетах и входе `paid`: выручка по шапке, затраты и запас r плана.
    /// None — монет нет или число не помещается.
    pub fn profit_at(&self, coins: Decimal, paid: Decimal) -> Option<Decimal> {
        if coins <= Decimal::ZERO || self.step <= Decimal::ZERO {
            return None;
        }
        let sell = if coins >= self.qty {
            self.sell_qty
        } else {
            let lost = self.qty.checked_sub(coins)?.checked_mul(self.per_a)?;
            let left = self.arrive.checked_sub(lost)?.checked_sub(self.unit)?;
            let lots = left.max(Decimal::ZERO).checked_div(self.step)?.floor();
            lots.checked_mul(self.step)?.min(self.sell_qty)
        };
        self.proceeds
            .checked_mul(sell)?
            .checked_div(self.sell_qty)?
            .checked_sub(paid)?
            .checked_sub(self.fixed)?
            .checked_sub(self.coin.checked_mul(paid)?.checked_div(coins)?)
    }
}

/// Признак: чья покупка и числа плана.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub deal: String,
    pub contract: Option<Address>,
    pub model: Model,
}

struct Slot {
    mark: Mark,
    /// Сумма минимумов выхода долей последней сборки (exec/leg_min.rs), монет.
    min: Cell<Option<Decimal>>,
}

tokio::task_local! { static MARK: Option<Slot>; }

/// Выполняет покупку с признаком. None — признака нет (поведение до решения 591).
pub async fn scope<T>(mark: Option<Mark>, future: impl Future<Output = T>) -> T {
    let min = Cell::new(None);
    MARK.scope(mark.map(|mark| Slot { mark, min }), future)
        .await
}

fn on<R>(req: &TradeRequest, f: impl FnOnce(&Slot) -> R) -> Option<R> {
    let found = MARK.try_with(|s| {
        let s = s.as_ref()?;
        let same = req.side == Side::Buy
            && req.deal_id == s.mark.deal
            && req.asset.contract == s.mark.contract
            && req.qty == s.mark.model.qty;
        same.then(|| f(s))
    });
    found.ok().flatten()
}

/// Числа плана для этого запроса. None — признака нет или запрос чужой.
pub fn of(req: &TradeRequest) -> Option<Model> {
    on(req, |s| s.mark.model)
}

/// Средняя цена плана для этого запроса (без признака адаптер восстанавливает её из худшей цены).
pub fn plan_price(req: &TradeRequest) -> Option<Decimal> {
    of(req).map(|m| m.avg)
}

/// Записывает сумму минимумов выхода сборки. None — не посчитана: чаевых не будет.
pub fn set_min(req: &TradeRequest, coins: Option<Decimal>) {
    let _ = on(req, |s| s.min.set(coins));
}

/// Под признаком отказ до отправки — «цена ушла» (QuoteMismatch, price_moved): ядро пересчитает план (решение 381).
pub fn moved(req: &TradeRequest, mut e: GatewayError) -> GatewayError {
    if of(req).is_none() {
        return e;
    }
    e.code = ErrorCode::QuoteMismatch;
    e.price_moved()
}

/// Прибыль для чаевых после покупки. Принимает: прибыль бюджета, вход сверх плана, фактический вход. Без признака —
/// прибыль минус `extra`, как раньше. С признаком — меньшее из «прибыль − extra·(q + K)/q» и прибыли на минимуме
/// выхода; минимум ещё не записан — None (чаевых нет).
pub fn after_buy(profit: Decimal, extra: Decimal, paid: Decimal) -> Option<Decimal> {
    let slot = MARK.try_with(|s| s.as_ref().map(|s| (s.mark.model, s.min.get())));
    let Some((m, min)) = slot.ok().flatten() else {
        return profit.checked_sub(extra);
    };
    let rise = extra
        .checked_mul(m.qty.checked_add(m.coin)?)?
        .checked_div(m.qty)?;
    Some(profit.checked_sub(rise)?.min(m.profit_at(min?, paid)?))
}

/// Гарантирован ли выход внешней сборки (KyberSwap): монеты сборки за вычетом её допуска не меньше минимума по порогу
/// прибыли и границы цены. Признака нет — всегда да. Ошибки: текст причины.
pub fn covers(
    req: &TradeRequest,
    (coins, paid): (Decimal, Decimal),
    bps: u64,
) -> Result<(), String> {
    let Some(m) = of(req) else { return Ok(()) };
    let keep = Decimal::ONE - Decimal::from(bps) / Decimal::from(10_000);
    let need = m
        .q_min(paid)
        .and_then(|q| Some(q.max(paid.checked_div(m.bound)?)));
    match need {
        Some(need) if coins * keep >= need => Ok(()),
        _ => Err(format!(
            "гарантированный выход сборки {} (допуск {bps} б.п.) меньше минимума по порогу прибыли {}",
            coins * keep,
            need.map_or("?".into(), |n| n.to_string())
        )),
    }
}
