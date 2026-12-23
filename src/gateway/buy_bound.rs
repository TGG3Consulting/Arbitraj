//! Файл: gateway/buy_bound.rs
//! Что делает: решение 591 (меняет 381) — признак задачи «покупка DEX с границей по порогу прибыли»: числа плана, по
//! которым адаптер DEX ставит минимум выхода, и сумма этого минимума для чаевых. Образец — gateway/tip_budget.rs.
//! Признак есть только у покупки DEX с продажей на бирже при заданной exec.dex_buy_bound_max_pct; действует только для
//! запроса той же сделки, контракта, количества и стороны Buy. Признака нет — всё как до решения 591.
//! Формулы и обозначения — gateway/buy_bound_model.rs.
//! Кто вызывает: core/buy_bound*.rs и core/executor.rs (ставят признак), exec/leg_min.rs, exec/verify_gate.rs,
//! exec/quoter_refetch_check.rs, exec/ur_short.rs, exec/executor/remeasure_bare.rs, kyberswap/trade_prep.rs (читают),
//! gateway/tip_budget.rs (after_buy).
//! От чего зависит: buy_bound_model.rs, core/types (TradeRequest), gateway/errors.rs. Запросов, замков и await нет.
//! Настройки: через core/buy_bound_read.rs — exec.dex_buy_bound_max_pct.

use std::cell::Cell;
use std::future::Future;

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::{Side, TradeRequest};

pub use super::buy_bound_model::Model;
use super::errors::{ErrorCode, GatewayError};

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

/// Идёт ли сейчас покупка с признаком (без сверки запроса — для подробностей ошибки, не для решений). Ошибок нет.
pub fn marked() -> bool {
    MARK.try_with(|s| s.is_some()).unwrap_or(false)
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
    let need = m.least(paid);
    match need {
        Some(need) if coins * keep >= need => Ok(()),
        _ => Err(format!(
            "гарантированный выход сборки {} (допуск {bps} б.п.) меньше минимума по порогу прибыли {}",
            coins * keep,
            need.map_or("?".into(), |n| n.to_string())
        )),
    }
}
