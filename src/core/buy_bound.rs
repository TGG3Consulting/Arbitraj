//! Файл: core/buy_bound.rs
//! Что делает: решение 591 (меняет 381) — граница цены покупки DEX по порогу прибыли, чистые функции. Было: граница =
//! средняя плана × (1 + exec.dex_slippage_pct) — сделка с прибылью выше порога срывалась при сдвиге цены больше
//! допуска. Стало (задана exec.dex_buy_bound_max_pct = M): граница W — цена, при которой прибыль плана равна порогу,
//! но не выше p0·(1 + M/100) и не выше денег сделки:
//!   W = min((R − C₀ − T_usd) / (q + K); (R − C₀) / (q·(1 + t) + K); p0·(1 + M/100); деньги / q).
//! Обозначения — gateway/buy_bound.rs. R − C₀ = P0 + (q + K)·p0, поэтому первые два члена — это
//! p0 + min((P0 − T_usd)/(q + K); (P0 − t·I0)/(q·(1 + t) + K)) проекта. Запас r — плана (его доля keep от цены покупки не
//! зависит, доля закрытия разницы с ростом цены не растёт — reserve.rs).
//! Деление Decimal округляет в обе стороны, поэтому каждое неравенство проверяется умножением; не сошлось — цена вниз
//! на единицу последнего знака, не больше STEPS раз, иначе остаётся средняя плана (она проверена первой).
//! Кто вызывает: core/buy_bound_read.rs.
//! От чего зависит: core/costs_types.rs (Calc, CostLine), core/unit_ratio.rs, gateway/buy_bound.rs (Model).
//! Настройки: нет (числа приходят от buy_bound_read.rs).

use rust_decimal::Decimal;

use crate::gateway::buy_bound::Model;

use super::costs_types::{Calc, CostLine};
use super::unit_ratio::UnitRatio;

/// Настройка: наибольшее превышение границы цены над средней плана, %.
pub const MAX: &str = "exec.dex_buy_bound_max_pct";

/// Сколько раз опустить цену на единицу последнего знака, если деление округлило вверх.
const STEPS: usize = 2;

/// Затраты в монете сделки (K): их costs_exit.rs оценивает по цене покупки, поэтому они растут вместе с ней. Не
/// входят: «в цене», «в количестве» и этап «B» при разных единицах площадок (там цена продажи). Принимает: строки
/// плана, тикер монеты, одинаковы ли единицы. None — число не помещается.
pub fn coin_costs(lines: &[CostLine], coin: &str, same_units: bool) -> Option<Decimal> {
    lines
        .iter()
        .filter(|l| !l.in_price && !l.in_qty && l.asset == coin)
        .filter(|l| same_units || l.stage != "B")
        .try_fold(Decimal::ZERO, |sum, l| sum.checked_add(l.amount))
}

/// Одна минимальная единица перевода в единицах B: перевод считается через целые единицы токена (costs_exit.rs
/// transferred) и может потерять до одной. Обычный токен — 0. Ошибки: decimals неизвестны.
pub fn unit_b(units: UnitRatio) -> Result<Decimal, String> {
    if units.buy_per_raw == Decimal::ONE && units.sell_per_raw == Decimal::ONE {
        return Ok(Decimal::ZERO);
    }
    let dec = units
        .raw_decimals
        .ok_or("неизвестны decimals перевода масштабируемого токена")?;
    let atom = Decimal::new(1, u32::from(dec).min(Decimal::MAX_SCALE));
    atom.checked_mul(units.sell_per_raw)
        .ok_or_else(|| "единица перевода не помещается в число".into())
}

/// Числа плана для границы. Принимает: план, шаг пары B, пороги (сумма, %). Возвращает: модель с границей = средняя
/// плана. Ошибки: текст (шаг не больше нуля, числа не помещаются).
pub fn model(
    c: &Calc,
    step: Decimal,
    (min_usd, min_pct): (Decimal, Decimal),
) -> Result<Model, String> {
    let big = || "числа плана не помещаются — граница цены не считается".to_string();
    if step <= Decimal::ZERO || c.qty <= Decimal::ZERO || c.proceeds <= Decimal::ZERO {
        return Err(format!(
            "граница цены не считается: объём {}, выручка {}, шаг пары {step}",
            c.qty, c.proceeds
        ));
    }
    let same = c.units_b_per_a.is_identity();
    let coin = coin_costs(&c.costs, &c.direction.asset.ticker, same).ok_or_else(big)?;
    let avg = c.buy_quote.avg_price;
    let fixed = coin
        .checked_mul(avg)
        .and_then(|k| c.costs_usdt.checked_sub(k))
        .ok_or_else(big)?;
    Ok(Model {
        qty: c.qty,
        avg,
        bound: avg,
        proceeds: c.proceeds,
        sell_qty: c.sell_qty,
        arrive: c.arrive,
        per_a: c.units_b_per_a.to_sell(Decimal::ONE)?,
        unit: unit_b(c.units_b_per_a)?,
        step,
        coin,
        fixed,
        min_usd,
        min_pct,
    })
}

/// Прибыль плана, если все q монет куплены по цене w. None — не помещается.
pub fn full_profit(m: &Model, w: Decimal) -> Option<Decimal> {
    m.proceeds
        .checked_sub(m.qty.checked_add(m.coin)?.checked_mul(w)?)?
        .checked_sub(m.fixed)
}

/// Цена, при которой прибыль равна большему из порогов (до проверки умножением). None — не помещается.
fn at_floor(m: &Model) -> Option<Decimal> {
    let left = m.proceeds.checked_sub(m.fixed)?;
    let usd = left
        .checked_sub(m.min_usd)?
        .checked_div(m.qty.checked_add(m.coin)?)?;
    let share = m.min_pct.checked_div(Decimal::ONE_HUNDRED)?;
    let base = m.qty.checked_mul(Decimal::ONE.checked_add(share)?)?;
    Some(usd.min(left.checked_div(base.checked_add(m.coin)?)?))
}

/// Граница цены W. Принимает: модель, предел M в %, деньги сделки (q·W не больше их). Возвращает: модель с границей.
/// Ошибки: текст — при средней цене плана прибыль уже ниже порога или денег не хватает; числа не помещаются.
pub fn bound(m: Model, max_pct: Decimal, money: Decimal) -> Result<Model, String> {
    let big = || "числа плана не помещаются — граница цены не считается".to_string();
    let share = max_pct
        .checked_div(Decimal::ONE_HUNDRED)
        .and_then(|s| s.checked_add(Decimal::ONE));
    let top = share.and_then(|s| s.checked_mul(m.avg)).ok_or_else(big)?;
    let fits = |w: Decimal| -> Option<bool> {
        let paid = m.qty.checked_mul(w)?;
        Some(w <= top && paid <= money && full_profit(&m, w)? >= m.floor(paid)?)
    };
    if !fits(m.avg).ok_or_else(big)? {
        let paid = m.qty.checked_mul(m.avg).ok_or_else(big)?;
        return Err(format!(
            "граница цены по порогу прибыли: по плану прибыль {} при пороге {}, вложить {} из {money} — ордер не ставится",
            full_profit(&m, m.avg).ok_or_else(big)?.round_dp(6),
            m.floor(paid).ok_or_else(big)?.round_dp(6),
            paid.round_dp(6)
        ));
    }
    let purse = money.checked_div(m.qty).ok_or_else(big)?;
    let mut w = at_floor(&m).ok_or_else(big)?.min(top).min(purse);
    for _ in 0..STEPS {
        if fits(w).ok_or_else(big)? {
            break;
        }
        w -= Decimal::new(1, w.scale());
    }
    if w < m.avg || !fits(w).ok_or_else(big)? {
        w = m.avg;
    }
    Ok(Model {
        bound: w.normalize(),
        ..m
    })
}

/// Строка хронологии: граница, на сколько она выше плана и чем ограничена. Ошибок нет.
pub fn note(m: &Model, max_pct: Decimal, money: Decimal) -> String {
    let over = |v: Decimal| {
        (v - m.avg)
            .checked_div(m.avg)
            .and_then(|x| x.checked_mul(Decimal::ONE_HUNDRED))
            .map_or("?".into(), |x| x.round_dp(4).normalize().to_string())
    };
    format!(
        "Граница цены покупки {} (+{}% к средней плана {}): прибыль на ней не ниже порога; предел \
         exec.dex_buy_bound_max_pct {}%, денег до {} (решение 591)",
        m.bound.round_dp(12).normalize(),
        over(m.bound),
        m.avg.round_dp(12).normalize(),
        max_pct.normalize(),
        money.round_dp(4).normalize()
    )
}

/// Деньги ордера. Принимает: предел ордера, прежнее списание плана без комиссии, свободно, идущие покупки. Ошибок нет.
pub fn money(order_cap: Decimal, spend: Decimal, free: Option<Decimal>, busy: Decimal) -> Decimal {
    free.map_or(order_cap, |f| order_cap.min(spend.max(f - busy)))
}

/// Допуски, которые откажут раньше границы (меньше M). Принимает: M, допуск квотера, предел верификации. None — таких нет.
pub fn tighter(max: Decimal, quoter: Option<Decimal>, drift: Option<Decimal>) -> Option<String> {
    let low = [
        ("dex.quoter_max_diff_pct", quoter),
        ("verify.max_price_drift_pct", drift),
    ]
    .into_iter()
    .filter_map(|(k, v)| {
        v.filter(|v| *v < max)
            .map(|v| format!("{k} = {}%", v.normalize()))
    })
    .collect::<Vec<_>>();
    (!low.is_empty()).then(|| {
        format!(
            "{MAX} = {}%, а {} меньше: отказ сверки может прийти раньше границы цены (решение 591)",
            max.normalize(),
            low.join(", ")
        )
    })
}
