//! Сравнение рабочего резерва и резерва по σ_T. На входе фиксируются ряд и параметры,
//! диагностический расчёт и запись core.sigma_check выполняются отдельно от сделки.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Utc};
use rust_decimal::{Decimal, MathematicalOps};
use serde::Serialize;
use serde_json::json;
use tokio::sync::Semaphore;

use crate::core::types::{Cost, CostKind, Direction, Quote, Side};
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::storage::journal::Level;

use super::convert::{self, Rates};
use super::costs_types::CostLine;
use super::dirctx::DirCtx;
use super::engine::{Core, lk};
use super::vol::Volatility;
use super::vol_horizon::Horizon;

/// Сравнение σ запаса (только журнал, решение 358).
#[derive(Debug, Clone, Serialize)]
pub struct SigmaCheck {
    /// Горизонт T, секунды (время в пути плана).
    pub horizon_s: Decimal,
    /// σ плана — по ней считан запас и принято решение (с границей profit.sigma_floor_per_s).
    pub sigma_plan: Decimal,
    /// σ ряда без границы (vol.rs measure); None — не измерена.
    pub sigma_series: Option<Decimal>,
    /// σ на горизонте T и признаки ряда (vol_horizon.rs); None — ряда нет.
    pub horizon: Option<Horizon>,
    /// σ_T с той же границей profit.sigma_floor_per_s [B], что у σ плана.
    pub sigma_t_plan: Option<Decimal>,
    /// σ_T² / σ ряда² — во сколько раз «σ ряда, растянутая на T» больше (< 1) или меньше (> 1) движения за T.
    pub variance_ratio: Option<Decimal>,
    /// Запас по σ_T плана, USDT, и прибыль расчёта с ним вместо прежнего запаса (заполняет costs.rs).
    pub reserve_t_usdt: Option<Decimal>,
    pub profit_t_usd: Option<Decimal>,
    /// Почему части нет (окно не задано, σ не измерена, граница в неверном виде).
    pub note: Option<String>,
    /// Решение 390 (ревью t176, Н3): e^(−k·σ_T плана·√T) — один раз на план входа (entry, reserve.rs keep_of), не на
    /// точку объёма; None — нет σ_T или √T. В JSON не пишется.
    #[serde(skip)]
    pub keep_t: Option<Decimal>,
}

/// Что делает: сравнение σ для плана входа (см. шапку). Принимает: ряды σ, хранилище, направление, σ плана, T плана,
/// сейчас. Возвращает: сравнение. Ошибок нет: причины — в поле note.
pub fn of(
    vol: &mut Volatility,
    s: &Store,
    d: &Direction,
    sigma_plan: Decimal,
    horizon_s: Decimal,
    now: DateTime<Utc>,
) -> SigmaCheck {
    let mut c = SigmaCheck {
        horizon_s,
        sigma_plan,
        sigma_series: None,
        horizon: None,
        sigma_t_plan: None,
        variance_ratio: None,
        reserve_t_usdt: None,
        profit_t_usd: None,
        note: None,
        keep_t: None,
    };
    let window = match s.integer("profit.sigma_window_min", At::default()) {
        Ok(w) => w,
        Err(e) => {
            c.note = Some(e.message);
            return c;
        }
    };
    let (b, a) = (&d.sell_on, &d.buy_on);
    match vol.measure(b, &d.asset, Side::Sell, a, window, now) {
        Ok((sigma, _)) => c.sigma_series = Some(sigma),
        Err(e) => c.note = Some(e),
    }
    c.horizon = vol.horizon(b, &d.asset, Side::Sell, a, window, now, horizon_s);
    let floor =
        match super::reserve::opt(s.decimal("profit.sigma_floor_per_s", super::reserve::at_b(d))) {
            Ok(f) => f,
            Err(e) => {
                c.note = Some(e);
                None
            }
        };
    let sigma_t = c.horizon.as_ref().and_then(|h| h.sigma_t);
    c.sigma_t_plan = sigma_t.map(|st| floor.map_or(st, |f| st.max(f)));
    if let (Some(st), Some(ss)) = (sigma_t, c.sigma_series)
        && !ss.is_zero()
    {
        c.variance_ratio = Some((st / ss).powi(2));
    }
    c
}

/// Что делает: запас по σ_T плана и прибыль с ним (только поля сравнения). Принимает: сравнение (keep_t — доля по σ_T),
/// контекст направления (доля закрытия, котируемая монета A), выручку, средние цены покупки и продажи, прежний запас в
/// USDT, прибыль расчёта, курсы затрат. Возвращает: копию с reserve_t_usdt и profit_t_usd (None — нет σ_T, √T или
/// курса). Ошибок нет.
#[allow(clippy::too_many_arguments)]
pub fn priced(
    c: &SigmaCheck,
    cx: &DirCtx,
    proceeds: Decimal,
    buy_avg: Decimal,
    sell_avg: Decimal,
    reserve_usdt: Decimal,
    profit: Decimal,
    rates: &Rates,
) -> SigmaCheck {
    price(
        c,
        cx.closure_share,
        proceeds,
        buy_avg,
        sell_avg,
        reserve_usdt,
        profit,
        exchange_rate(&cx.quote[0], rates),
    )
}

#[allow(clippy::too_many_arguments)]
fn price(
    c: &SigmaCheck,
    closure_share: Option<Decimal>,
    proceeds: Decimal,
    buy_avg: Decimal,
    sell_avg: Decimal,
    reserve_usdt: Decimal,
    profit: Decimal,
    exchange_rate: Option<Decimal>,
) -> SigmaCheck {
    let mut out = c.clone();
    let Some(keep_t) = c.keep_t else {
        return out;
    };
    let amount = super::reserve::amount(keep_t, proceeds, closure_share, buy_avg, sell_avg);
    let converted = if amount.is_zero() {
        Some(Decimal::ZERO)
    } else {
        exchange_rate.map(|rate| amount * rate)
    };
    if let Some(u) = converted {
        out.reserve_t_usdt = Some(u);
        out.profit_t_usd = Some(profit + reserve_usdt - u);
    }
    out
}

fn exchange_rate(quote: &str, rates: &Rates) -> Option<Decimal> {
    let unit = Cost::new(CostKind::PriceMoveReserve, Decimal::ONE, quote, false);
    convert::to_usdt(&unit, rates).ok()
}

/// Ряд, время и настройки приходится фиксировать до отправки. Сам расчёт читает только эту копию.
pub struct Input {
    series: Volatility,
    settings: Store,
    direction: Direction,
    at: DateTime<Utc>,
    sigma_plan: Decimal,
    horizon_s: Decimal,
    k: Decimal,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Input")
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

pub fn capture(
    core: &Core,
    s: &Store,
    d: &Direction,
    sigma: Decimal,
    horizon: Decimal,
    k: Decimal,
) -> Arc<Input> {
    let series = lk(&core.inner.vol).copy_of(&d.sell_on, &d.asset, Side::Sell, &d.buy_on);
    Arc::new(Input::freeze(series, s, d, Utc::now(), sigma, horizon, k))
}

impl Input {
    pub fn freeze(
        series: Volatility,
        settings: &Store,
        direction: &Direction,
        at: DateTime<Utc>,
        sigma_plan: Decimal,
        horizon_s: Decimal,
        k: Decimal,
    ) -> Self {
        Self {
            series,
            settings: settings.pinned(),
            direction: direction.clone(),
            at,
            sigma_plan,
            horizon_s,
            k,
        }
    }

    pub fn calculate(&self) -> SigmaCheck {
        let d = &self.direction;
        let mut series = self
            .series
            .copy_of(&d.sell_on, &d.asset, Side::Sell, &d.buy_on);
        let mut check = of(
            &mut series,
            &self.settings,
            d,
            self.sigma_plan,
            self.horizon_s,
            self.at,
        );
        check.keep_t = check
            .sigma_t_plan
            .and_then(|s| super::reserve::keep_of(self.k, s, self.horizon_s));
        check
    }

    pub fn enqueue_sieved(self: &Arc<Self>, core: &Core) {
        enqueue(core, self.clone(), None, self.at, None, "candidate_sieved");
    }
}

#[derive(Debug, Clone)]
pub struct Pending {
    input: Arc<Input>,
    pricing: Option<Pricing>,
}

#[derive(Debug, Clone)]
struct Pricing {
    closure_share: Option<Decimal>,
    proceeds: Decimal,
    buy_avg: Decimal,
    sell_avg: Decimal,
    reserve_usdt: Decimal,
    profit: Decimal,
    exchange_rate: Option<Decimal>,
}

pub fn prepare(
    cx: &DirCtx,
    costs: &[CostLine],
    proceeds: Decimal,
    qa: &Quote,
    qb: &Quote,
    profit: Decimal,
    rates: &Rates,
) -> Option<Box<Pending>> {
    let input = cx.sigma_check.clone()?;
    Some(Box::new(Pending {
        input,
        pricing: Some(Pricing {
            closure_share: cx.closure_share,
            proceeds,
            buy_avg: cx.units_b_per_a.to_buy(qa.avg_price).ok()?,
            sell_avg: qb.avg_price,
            reserve_usdt: costs
                .iter()
                .find(|l| l.kind == CostKind::PriceMoveReserve)
                .and_then(|l| l.usdt)
                .unwrap_or_default(),
            profit,
            exchange_rate: exchange_rate(&cx.quote[0], rates),
        }),
    }))
}

impl Pending {
    pub fn calculate(&self) -> SigmaCheck {
        let d = &self.direction;
        let mut series = self
            .series
            .copy_of(&d.sell_on, &d.asset, Side::Sell, &d.buy_on);
        let mut check = of(
            &mut series,
            &self.settings,
            d,
            self.sigma_plan,
            self.horizon_s,
            self.at,
        );
        check.keep_t = check
            .sigma_t_plan
            .and_then(|s| super::reserve::keep_of(self.k, s, self.horizon_s));
        check
    }

    pub fn enqueue_sieved(self: &Arc<Self>, core: &Core) {
        enqueue(core, self.clone(), None, self.at, None, "candidate_sieved");
    }
}

#[derive(Debug, Clone)]
pub struct Pending {
    input: Arc<Input>,
    pricing: Option<Pricing>,
}

#[derive(Debug, Clone)]
struct Pricing {
    closure_share: Option<Decimal>,
    proceeds: Decimal,
    buy_avg: Decimal,
    sell_avg: Decimal,
    reserve_usdt: Decimal,
    profit: Decimal,
    exchange_rate: Option<Decimal>,
}

pub fn prepare(
    cx: &DirCtx,
    costs: &[CostLine],
    proceeds: Decimal,
    qa: &Quote,
    qb: &Quote,
    profit: Decimal,
    rates: &Rates,
) -> Option<Box<Pending>> {
    let input = cx.sigma_check.clone()?;
    Some(Box::new(Pending {
        input,
        pricing: Some(Pricing {
            closure_share: cx.closure_share,
            proceeds,
            buy_avg: cx.units_b_per_a.to_buy(qa.avg_price).ok()?,
            sell_avg: qb.avg_price,
            reserve_usdt: costs
                .iter()
                .find(|l| l.kind == CostKind::PriceMoveReserve)
                .and_then(|l| l.usdt)
                .unwrap_or_default(),
            profit,
            exchange_rate: exchange_rate(&cx.quote[0], rates),
        }),
    }))
}

impl Pending {
    /// A mixed-settlement model records the frozen series without a comparable single-currency reserve.
    pub(super) fn unpriced(input: &Arc<Input>) -> Box<Self> {
        Box::new(Self {
            input: input.clone(),
            pricing: None,
        })
    }

    pub fn calculate(&self) -> SigmaCheck {
        let check = self.input.calculate();
        let Some(p) = &self.pricing else { return check };
        price(
            &check,
            p.closure_share,
            p.proceeds,
            p.buy_avg,
            p.sell_avg,
            p.reserve_usdt,
            p.profit,
            p.exchange_rate,
        )
    }

    pub fn enqueue(&self, core: &Core, plan_at: DateTime<Utc>, deal_id: &str, attempt: u64) {
        enqueue(
            core,
            self.input.clone(),
            Some(Box::new(self.clone())),
            plan_at,
            Some((deal_id, attempt)),
            "buy_plan",
        );
    }

    pub fn enqueue_candidate(&self, core: &Core, plan_at: DateTime<Utc>, source: &'static str) {
        enqueue(
            core,
            self.input.clone(),
            Some(Box::new(self.clone())),
            plan_at,
            None,
            source,
        );
    }
}

// Один CPU-расчёт за раз. Ограниченная очередь никогда не задерживает отправку.
static DEAL_QUEUE: Semaphore = Semaphore::const_new(64);
static CANDIDATE_QUEUE: Semaphore = Semaphore::const_new(8);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static WORKER: Semaphore = Semaphore::const_new(1);

fn enqueue(
    core: &Core,
    input: Arc<Input>,
    pricing: Option<Box<Pending>>,
    plan_at: DateTime<Utc>,
    attempt: Option<(&str, u64)>,
    source: &'static str,
) {
    let queue = if attempt.is_some() {
        &DEAL_QUEUE
    } else {
        &CANDIDATE_QUEUE
    };
    let Ok(queued) = queue.try_acquire() else {
        DROPPED.fetch_add(1, Ordering::Relaxed);
        return;
    };
    let deps = core.inner.deps.clone();
    let attempt = attempt.map(|(id, retry)| (id.to_owned(), retry));
    tokio::spawn(async move {
        let _queued = queued;
        let dropped = DROPPED.swap(0, Ordering::Relaxed);
        if dropped != 0 {
            tracing::warn!(dropped, "очередь диагностики sigma была заполнена");
        }
        let Ok(worker) = WORKER.acquire().await else {
            return;
        };
        let snapshot = input.clone();
        let result = tokio::task::spawn_blocking(move || match pricing {
            Some(p) => p.calculate(),
            None => snapshot.calculate(),
        })
        .await;
        drop(worker);
        let d = &input.direction;
        match result {
            Ok(check) => {
                deps.log(
                    Level::Info,
                    "core.sigma_check",
                    Some(&d.buy_on.0),
                    format!(
                        "{} {} → {}: диагностика резерва",
                        d.asset.ticker, d.buy_on.0, d.sell_on.0
                    ),
                    Some(json!({
                        "source": source, "deal_id": attempt.as_ref().map(|a| &a.0),
                        "attempt": attempt.as_ref().map(|a| a.1), "plan_at": plan_at,
                        "snapshot_at": input.at, "direction": d, "sigma_check": check,
                    })),
                )
                .await;
            }
            Err(error) => tracing::warn!(%error, "фоновая диагностика sigma завершилась ошибкой"),
        }
    });
}

#[cfg(test)]
#[path = "reserve_check_delivery_tests.rs"]
mod delivery_tests;
