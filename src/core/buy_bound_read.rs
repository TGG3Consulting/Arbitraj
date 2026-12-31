//! Файл: core/buy_bound_read.rs
//! Что делает: решение 591 — всё, что нужно ордеру покупки сделки, одним синхронным вызовом: граница цены DEX
//! (buy_bound.rs), признак для адаптера (gateway/buy_bound.rs) и бюджет чаевых (tip_budget.rs admitted — как раньше).
//! Только план, настройки и память ядра: ни запросов, ни await. Повтор на том же плане даёт тот же ответ.
//!
//! - Покупка на бирже — лимит = худший уровень плана (решение 262), признака нет.
//! - DEX, exec.dex_buy_bound_max_pct не задана — границы нет (None): trade_ops.rs считает её как раньше (worst.rs).
//! - DEX, продажа не на бирже — то же и строка в хронологии (формула доказана для стакана биржи).
//! - DEX, задана — граница W и признак. Не считается — ошибка: ордера нет, сделка закрывается с этой причиной.
//!
//! Деньги: q·W не больше предела ордера плана (Calc::order_cap) и не больше max(прежнее списание плана, свободно − О),
//! где О — идущие покупки этого же кошелька (others): они могли ещё не уйти из прочитанного баланса. О ограничивает
//! только прибавку: сделку, которая проходит по прежнему списанию, чужая покупка не отменяет. Баланс не прочитан
//! (решение 266, Read::Missed) — только предел ордера.
//! Сверка чисел (check_limits): dex.quoter_max_diff_pct или verify.max_price_drift_pct меньше M — отказ придёт раньше
//! границы; строка в хронологию и запись core.buy_bound в журнал (один раз на изменение чисел), сделка идёт дальше.
//! Кто вызывает: core/executor.rs (каждый виток покупки, решение 381).
//! От чего зависит: buy_bound.rs, tip_budget.rs, venue_dir.rs (пороги), dirctx_venue.rs (шаг пары B), unsettled.rs, engine.rs,
//! storage/journal_counted.rs. Замки по очереди, не вложенно: набор unsettled, затем deals.
//! Настройки: exec.dex_buy_bound_max_pct, dex.quoter_max_diff_pct, verify.max_price_drift_pct [площадка DEX];
//! money.min_profit_usd, money.min_profit_pct (venue_dir.rs).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{OwnPx, Side, VenueId};
use crate::gateway::buy_bound::Mark;
use crate::gateway::contract::VenueKind;
use crate::gateway::tip_budget::ProfitBudget;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::buy_bound::{self as pure, MAX, money, tighter};
use super::costs::Calc;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Вид записи журнала.
pub const KIND: &str = "core.buy_bound";

type Numbers = (Decimal, Option<Decimal>, Option<Decimal>);
/// Какие числа площадки уже записаны в журнал.
static NOTED: LazyLock<Mutex<HashMap<String, Numbers>>> = LazyLock::new(Default::default);

/// Что передать ордеру: худшая цена (None — считает trade_ops.rs), признак, чаевые, строки хронологии.
pub struct Order {
    pub worst: Option<OwnPx>,
    pub mark: Option<Mark>,
    pub tips: Option<ProfitBudget>,
    pub notes: Vec<String>,
}

/// Граница, признак и чаевые для ордера покупки (см. шапку). Принимает: ядро, сделку, план, предел списания и свободно
/// на площадке покупки (None — не прочитано). Ошибки: текст причины — ордера нет.
pub fn order(
    core: &Core,
    deal: &Deal,
    plan: &Calc,
    cap: Decimal,
    free: Option<Decimal>,
) -> Result<Order, String> {
    let d = &deal.direction;
    let mut out = Order {
        worst: Some(plan.own_buy_worst()),
        mark: None,
        tips: super::tip_budget::admitted(
            core,
            &d.buy_on,
            d,
            plan.invested,
            plan.profit_usd,
            plan.buy_quote.at,
            Some((Side::Buy, plan.invested)),
        ),
        notes: Vec::new(),
    };
    if super::trade_ops::kind(core, &d.buy_on) != Ok(VenueKind::Dex) {
        return Ok(out);
    }
    out.worst = None;
    let Some(max) = read(core, &d.buy_on, MAX) else {
        return Ok(out);
    };
    if super::trade_ops::kind(core, &d.sell_on)? != VenueKind::Cex {
        out.notes.push(format!(
            "Граница цены покупки — как без {MAX}: продажа на {} не по стакану биржи (решение 591)",
            d.sell_on.0
        ));
        return Ok(out);
    }
    let ticker = super::venue_ticker::ticker_on(core, &d.asset, &d.sell_on);
    let step = super::dirctx_venue::pair_rules(core, &d.sell_on, &ticker, &d.sell_cash)?
        .ok_or_else(|| format!("{}: шаг пары {ticker} неизвестен", d.sell_on.0))?
        .step_size;
    let limits = super::venue_dir::thresholds_dir(core, d)
        .map_err(|e| format!("граница цены: порог прибыли не читается: {e}"))?;
    let busy = others(core, deal, max);
    let sum = money(
        plan.order_cap(cap),
        plan.spend_max - plan.spend_fee,
        free,
        busy,
    );
    let m = pure::bound(pure::model(plan, step, limits)?, max, sum)?;
    out.notes.push(pure::note(&m, max, sum));
    out.notes.extend(check_limits(core, &d.buy_on, max));
    out.worst = Some(OwnPx::new(m.bound));
    out.mark = Some(Mark {
        deal: deal.id.clone(),
        contract: d.asset.contract,
        model: m,
    });
    Ok(out)
}

fn read(core: &Core, v: &VenueId, name: &str) -> Option<Decimal> {
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    core.inner.deps.settings.decimal(name, at).ok()
}

/// Сколько могут списать другие идущие покупки того же кошелька (кошелёк неизвестен — считается).
fn others(core: &Core, own: &Deal, max_pct: Decimal) -> Decimal {
    let ids = super::unsettled::ids(core);
    let deals = lk(&core.inner.deals);
    ids.iter()
        .filter(|id| **id != own.id)
        .filter_map(|id| deals.get(id))
        .filter(|x| x.direction.buy_on == own.direction.buy_on)
        .filter(|x| {
            x.dex_account.is_none() || own.dex_account.is_none() || x.dex_account == own.dex_account
        })
        .filter(|x| may_spend(x, own.decided_at))
        .map(|x| spend_of(x, max_pct))
        .sum()
}

/// Могла ли покупка сделки списать деньги после расчёта нашей: ордер ещё идёт или исход неизвестен (шаг Buying /
/// Halted без покупки), либо исполнилась не раньше `since`. Ошибок нет.
pub fn may_spend(x: &Deal, since: Option<DateTime<Utc>>) -> bool {
    match &x.buy {
        None => matches!(x.step, Step::Buying | Step::Halted),
        Some(b) => since.is_none_or(|t| b.finished_at >= t),
    }
}

/// Наибольшее списание покупки по её плану: прежнее spend_max или вложенное × (1 + M/100). Ошибок нет.
pub fn spend_of(x: &Deal, max_pct: Decimal) -> Decimal {
    let get = |k: &str| {
        let v = x.plan.get(k)?.clone();
        serde_json::from_value::<Decimal>(v).ok()
    };
    let top = Decimal::ONE + max_pct / Decimal::ONE_HUNDRED;
    let bought = get("invested").unwrap_or_default() * top;
    get("spend_max").unwrap_or_default().max(bought)
}

fn check_limits(core: &Core, v: &VenueId, max: Decimal) -> Option<String> {
    let quoter = read(core, v, "dex.quoter_max_diff_pct");
    let drift = read(core, v, "verify.max_price_drift_pct");
    let text = tighter(max, quoter, drift);
    let mut noted = lk(&NOTED);
    if text.is_none() {
        noted.remove(&v.0);
    } else if noted.insert(v.0.clone(), (max, quoter, drift)) != Some((max, quoter, drift)) {
        let line = format!("{}: {}", v.0, text.as_deref().unwrap_or_default());
        let j = &core.inner.deps.journal;
        if let Some(t) = j.counted_queued(Level::Warn, KIND, Some(&v.0), line, None) {
            j.forget_queued(t);
        }
    }
    text
}

#[cfg(test)]
#[path = "buy_bound_read_tests.rs"]
mod tests;
