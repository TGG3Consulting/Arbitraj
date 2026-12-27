//! Файл: venues/bsc_dex/closed/price.rs
//! Что делает: решение 627 — минимум выхода и чаевые покупки.
//! Чаевые сверх нижних — по матрице площадки (решение 643) или долей прибыли сверх порога (closed/tip_rule.rs), а за газ — не
//! больше send.tip_cap_gwei. P — прибыль, T — порог. Нет бюджета (прибыль не выше порога, курс монеты газа неизвестен или
//! устарел) — нижние; сделку это не отменяет. Нижние чаевые в плановой прибыли уже вычтены (quote/gas_base.rs).
//! Закрытая покупка с границей 591 (gateway/buy_bound.rs) и заданной send.private_buy_min_usd — широкий минимум. Сначала чаевые:
//! P — меньшее из плановой прибыли и прибыли на свежем выходе, T — наибольшее из порога сделки, send.private_buy_min_usd и
//! send.private_buy_min_pct от входа. Потом минимум: меньшее из [граница(T, чаевые)] и [большее из прежнего минимума и
//! границы(порог сделки, чаевые)]. Граница(порог, чаевые) — выход, при котором прибыль после чаевых равна порогу. Поэтому прибыль
//! на минимуме после чаевых не ниже порога сделки всегда и не ниже T, когда минимум широкий. exec.dex_slippage_pct и минимум
//! верификации в широкий минимум не входят: в открытом канале их запас стал бы местом для сэндвича, в закрытом его не видно.
//! Решение 735: деньги сделки границу широкого минимума не сужают. В 591 она — ещё и «деньги / q»: у покупки на весь предел сделки это
//! доли процента, и сделка с прибылью после соперника не проходила (FUSE 27.12.2026: вход 249 из 250, граница +0,5 %, после соперника
//! оставалось 43 %). Вход точный, больше `paid` не спишется при любой цене, поэтому граница — предел exec.dex_buy_bound_max_pct от плана,
//! а прибыль держит q_min.
//! Остальные покупки (без 591; Base и Arbitrum) — минимум прежний, T — порог сделки, P — прибыль на этом минимуме. У матрицы без
//! 591 P — плановая прибыль, как в BSC (gateway/tip_budget.rs after_buy).
//! Кто вызывает: closed/{path, send}.rs, pools/aero_mev.rs (top).
//! От чего зависит: closed/tip_rule.rs, gateway/{buy_bound, tip_budget}.rs, num.rs, quote/direct.rs.
//! Настройки: exec.dex_buy_bound_max_pct, send.private_buy_min_usd, send.private_buy_min_pct, send.tip_cap_gwei [площадка]; через tip_rule.rs.

use std::time::Instant;

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::TradeRequest;
use crate::gateway::errors::GatewayResult;
use crate::gateway::buy_bound::{self, Model};
use crate::gateway::tip_budget;

use super::super::ctx::Ctx;
use super::super::exec::{chain::Step, tip_gate, txs::Env};
use super::super::num;
use super::super::quote::{direct::ceil_units, gas_base};
use super::super::send::tx_price::TxPrice;
use super::tip_rule::Pay;

const WIDE: &str = "send.private_buy_min_usd";

/// Настройки покупки, прочитанные до расчёта.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    /// Порог прибыли широкого минимума: (сумма, % от входа). None — минимум прежний.
    pub wide: Option<(Decimal, Decimal)>,
    /// Предел границы цены над планом, % (решение 735). None — граница 591 как есть.
    pub top: Option<Decimal>,
    /// Чаевые. None — нижние.
    pub pay: Option<Pay>,
}

/// Чаевые сверх нижних на всю транзакцию.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tip {
    pub usd: Decimal,
    /// Цена монеты газа и до какого момента она свежая.
    pub native: Decimal,
    pub expires: Instant,
}

impl Rules {
    /// Читает настройки. Принимает: окружение, «путь закрытый», «чаевые можно поднимать». Ошибок нет: не задано — прежнее.
    pub fn read(ctx: &Ctx, closed: bool, tips: bool) -> Self {
        let some = |name: &str| ctx.dec(name).ok();
        let wide = some(WIDE).filter(|_| closed).map(|usd| (usd, some("send.private_buy_min_pct").unwrap_or_default()));
        let top = wide.and_then(|_| some(crate::core::buy_bound::MAX));
        Self { wide, top, pay: if tips { Pay::read(ctx) } else { None } }
    }

    pub fn tips(&self) -> bool {
        self.pay.is_some()
    }

    /// Чаевые сверх нижних. Принимает: прибыль, порог. None — бюджета нет. Ошибок нет.
    fn tip(&self, profit: Decimal, floor: Decimal) -> Option<Tip> {
        let b = tip_budget::current()?;
        let usd = self.pay.as_ref()?.usd(profit, floor, &b)?;
        let native = b.native_usdt.filter(|p| *p > Decimal::ZERO)?;
        Some(Tip { usd, native, expires: b.expires })
    }
}

impl Tip {
    /// Чаевые за газ, wei: нижние + добавка, не выше send.tip_cap_gwei. Принимает: окружение, газ транзакции — оценку без запаса
    /// лимита (решение 643): платится потраченный газ, а не лимит. Уйдёт до лимита — заплатим больше на запас. Возвращает: None —
    /// нижние (газ неизвестен, курс устарел, предел не задан или не выше нижних). Ошибок нет.
    pub fn over(&self, ctx: &Ctx, gas: u64) -> Option<u128> {
        if gas == 0 || Instant::now() >= self.expires {
            return None;
        }
        let floor = gas_base::tip_wei(ctx).ok()?;
        let cap = num::to_units(ctx.dec("send.tip_cap_gwei").ok()?, 9).and_then(|v| u128::try_from(v).ok())?;
        let coin = self.usd.checked_div(self.native)?.checked_div(Decimal::from(gas))?;
        let extra = u128::try_from(num::to_units(coin, num::NATIVE_DECIMALS)?).ok()?;
        Some(floor.saturating_add(extra).min(cap)).filter(|t| *t > floor)
    }

    /// Чаевые обычного канала (Base, Arbitrum): по газу плана, не дороже предела пары `cap` и предела пула (решение 628) — дороже остаются нижние, сделка
    /// идёт (как у закрытого пути). База блока — та же память, из которой её возьмёт отправка. Ошибки: база, запас цены.
    pub async fn open(&self, env: &Env, planned: u64, cap: Option<U256>) -> GatewayResult<Option<u128>> {
        let ctx = &env.ctx;
        let Some(tip) = self.over(ctx, planned) else {
            return Ok(None);
        };
        let (_, base) = env.gas.fees(ctx, &env.heads).await?;
        let price = TxPrice::Eip1559(gas_base::fees_with(ctx, base, tip)?, base);
        let fits = cap.is_none_or(|c| price.cap() <= c) && tip_gate::swap(ctx, &price).is_ok();
        Ok(fits.then_some(tip))
    }
}

/// До скольких wei за газ покупка этой площадки может поднять чаевые: send.tip_cap_gwei, когда есть правило чаевых
/// (матрица — и у кругов).
/// None — не поднимает. Нужно пулам, чья комиссия растёт с чаевыми (pools/aero_mev.rs). Ошибок нет.
pub fn top(ctx: &Ctx) -> Option<u128> {
    Pay::read(ctx)?;
    num::to_units(ctx.dec("send.tip_cap_gwei").ok()?, 9).and_then(|v| u128::try_from(v).ok())
}

/// Граница: наименьший выход, при котором прибыль после чаевых не ниже `floor`. `top` — предел цены над планом, % (решение 735): вход
/// не больше плана — ограничение деньгами снимается, берётся мягкая из двух верных границ. Ошибок нет: не считается — None.
fn least(m: &Model, top: Option<Decimal>, floor: Decimal, tip: Decimal, paid: Decimal, dec: u8) -> Option<U256> {
    let m = Model { min_usd: floor, min_pct: Decimal::ZERO, fixed: m.fixed.checked_add(tip)?, ..*m };
    let old = m.least(paid)?;
    let free = top.filter(|_| m.qty.checked_mul(m.bound).is_some_and(|most| paid <= most)).and_then(|pct| {
        let share = pct.checked_div(Decimal::ONE_HUNDRED)?.checked_add(Decimal::ONE)?;
        let bound = m.avg.checked_mul(share)?;
        if bound > m.bound { Model { bound, ..m }.least(paid) } else { None }
    });
    ceil_units(free.map_or(old, |x| x.min(old)), dec)
}

/// Чаевые и минимумы (см. шапку). Принимает: правила, запрос, (вход, ожидаемый выход), decimals выхода, ожидаемое каждой доли в
/// единицах, 1 − допуск, доли шагов с прежними минимумами. Возвращает: чаевые; сумму минимумов, если они стали ниже (уже
/// записаны в шаги). Ошибок нет: не считается — прежние минимумы и нижние чаевые.
pub fn apply(
    rules: &Rules,
    req: &TradeRequest,
    (paid, expected): (Decimal, Decimal),
    dec: u8,
    parts: &[U256],
    slip: Decimal,
    legs: &mut [Vec<Step>],
) -> (Option<Tip>, Option<U256>) {
    let old: Vec<U256> = legs.iter().map(|l| l.last().map_or(U256::ZERO, |s| s.order.min_out)).collect();
    let budget = tip_budget::current();
    let Some(m) = buy_bound::of(req) else {
        // Без границы 591: прибыль на прежнем минимуме — плановая минус весь допуск; у матрицы — плановая.
        let slip = if matches!(rules.pay, Some(Pay::Matrix(..))) { Decimal::ONE } else { slip };
        let tip = budget.and_then(|b| b.after_buy(paid)).and_then(|b| {
            let at_min = b.profit_usdt.checked_sub(paid.checked_mul(Decimal::ONE - slip)?)?;
            rules.tip(at_min, b.min_usdt)
        });
        return (tip, None);
    };
    let planned = |x: Option<Decimal>| x.map(|x| budget.map_or(x, |b| b.profit_usdt.min(x)));
    let Some(deal) = m.floor(paid) else {
        return (None, None);
    };
    let Some((usd, pct)) = rules.wide else {
        let sum = old.iter().fold(U256::ZERO, |a, x| a.saturating_add(*x));
        let at_min = num::to_decimal(sum, dec).and_then(|c| m.profit_at(c, paid));
        return (planned(at_min).and_then(|p| rules.tip(p, deal)), None);
    };
    let floor = deal.max(usd).max(paid * pct / Decimal::ONE_HUNDRED);
    let total = parts.iter().fold(U256::ZERO, |a, x| a.saturating_add(*x));
    let mut tip = planned(m.profit_at(expected, paid)).and_then(|p| rules.tip(p, floor));
    // Чаевые, с которыми порог сделки уже не держится (округление), не платятся.
    if tip.is_some_and(|t| least(&m, rules.top, deal, t.usd, paid, dec).is_none_or(|b| b > total)) {
        tip = None;
    }
    let paid_tip = tip.map_or(Decimal::ZERO, |t| t.usd);
    let bounds = least(&m, rules.top, floor, paid_tip, paid, dec).zip(least(&m, rules.top, deal, paid_tip, paid, dec));
    let Some((wide, narrow)) = bounds.filter(|_| !total.is_zero()) else {
        return (None, None);
    };
    let share = |b: U256, part: U256| b.checked_mul(part).map(|x| x.div_ceil(total));
    let new: Option<Vec<U256>> = old.iter().zip(parts).map(|(o, p)| Some(share(wide, *p)?.min(share(narrow, *p)?.max(*o)))).collect();
    let Some(new) = new.filter(|v| v.iter().all(|x| !x.is_zero())) else {
        return (None, None);
    };
    let lower = new.iter().zip(&old).any(|(n, o)| n < o);
    for ((leg, n), part) in legs.iter_mut().zip(&new).zip(parts) {
        scale(leg, *n, *part, slip, dec);
        if let Some(last) = leg.last_mut() {
            last.order.min_out = *n;
        }
    }
    // Сумма меняется и вверх: чаевые подняли границу порога сделки.
    let changed = lower || new != old;
    (tip, changed.then(|| new.iter().fold(U256::ZERO, |a, x| a.saturating_add(*x))))
}

/// Минимумы промежуточных шагов — во столько же раз ниже прежних, во сколько минимум доли ниже «ожидаемое × (1 − допуск)»: иначе
/// первый шаг откатывал бы обмен, который конечный минимум пропускает. Выход сделки держит конечный минимум. Ошибок нет.
fn scale(leg: &mut [Step], new: U256, part: U256, slip: Decimal, dec: u8) {
    let base = num::to_decimal(part, dec).and_then(|e| num::to_units(e * slip, dec)).filter(|b| new < *b);
    let (Some(base), Some(n)) = (base, leg.len().checked_sub(1)) else {
        return;
    };
    for s in &mut leg[..n] {
        if let Some(x) = s.order.min_out.checked_mul(new) {
            s.order.min_out = (x / base).max(U256::from(1u8));
        }
    }
}
