//! Файл: core/cash_route.rs
//! Что делает: решение 770, раздел 5.1 проекта — какой валютой R и какими обменами вернётся выручка сделки. Считается до сделки и только по памяти ядра:
//! запросов, записей и ожиданий нет.
//! - Кандидаты R — деньги биржи направления (quotes.rs known); у биржа ↔ биржа — общие для обеих.
//! - R годится, если адрес известен, биржа продажи её выводит, биржа покупки принимает, есть K и каждая нужная пара обмена: до вывода — на бирже продажи,
//!   после прихода — на бирже покупки или на кошельке DEX (пул через промежуточные монеты). Обменов не больше двух: по одному с каждой стороны.
//! - Порядок — меньше обменов; дальше цену на сумму плана даёт cash_route_cost.rs. Не годится ни один R — направления нет, причина — по каждому R.
//! - Продажа на DEX — только за валюту сети D: за другую R адаптер продавать не умеет до пакета П4.3.
//! - attach — маршрут окончательного плана: одна точка на все расчёты (final_depth.rs evaluate); unready — замок обмена до пакета П7.5.
//!
//! find зовётся, только если список валют задан хоть у одной биржи направления (applies): без списка расчёт прежний.
//! Кто вызывает: dirctx.rs (find), final_depth.rs (attach), candidates.rs, deal_cash.rs, refit.rs, buy_replan.rs (unready). От чего зависит: quotes.rs,
//! registry_chains.rs (адрес), net_ready.rs (строка сети биржи), market_read.rs (пара и стакан обмена), intermediate.rs, cash_unit.rs (K), cash_route_cost.rs.
//! Настройки: venue.quote_list, venue.quote_asset, venue.book_stale_ms, venue.networks_stale_s, dex.intermediate_enabled, dex.intermediate_tokens — чтение.

use rust_decimal::Decimal;
use serde::Serialize;

use crate::core::types::{Asset, Cash, ChainId, CoinNetworkInfo, Direction, Side, Unit, VenueId};
use crate::gateway::events::SpotPairState;
use crate::notify::human::venue as name;
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::costs::{Calc, Live, Source};
use super::costs_types::{CashPlan, OwnPlan};
use super::dirctx::DirCtx;
use super::engine::Core;
use super::size::Fail;

/// Один обмен валют маршрута.
#[derive(Debug, Clone, Serialize)]
pub struct Swap {
    pub at: VenueId,
    pub give: String,
    pub take: String,
    pub how: How,
}

/// Где и как меняем.
#[derive(Debug, Clone, Serialize)]
pub enum How {
    /// Парой биржи: базовая валюта, валюта пары, покупаем базовую (нет — продаём), правила пары.
    Pair {
        base: String,
        cash: Cash,
        buy: bool,
        #[serde(skip)]
        rules: Box<SpotPairState>,
    },
    /// На кошельке DEX: продаём токен `give` за валюту сети.
    Wallet(Asset),
}

/// Маршрут возврата выручки: обмен до вывода → перевод R → обмен после прихода.
#[derive(Debug, Clone, Serialize)]
pub struct Route {
    /// Валюта перевода R — с адресом и сетью.
    pub asset: Asset,
    /// Имя сети R у биржи, которая её выводит (продажа на DEX — которая принимает).
    pub net: String,
    /// Строка сети R у биржи продажи: комиссия, минимум и максимум вывода, в R. None — уходит с кошелька DEX.
    #[serde(skip)]
    pub out: Option<CoinNetworkInfo>,
    /// Строка сети R у биржи покупки: минимум депозита. None — приходит на кошелёк DEX.
    #[serde(skip)]
    pub into: Option<CoinNetworkInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Swap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Swap>,
}

impl Route {
    /// Обмены по порядку. Ошибок нет.
    pub fn swaps(&self) -> impl Iterator<Item = &Swap> {
        self.before.iter().chain(&self.after)
    }
}

/// Деньги направления: валюта покупки, валюта продажи, валюта сети D и сеть денег сделки.
pub struct Money<'a> {
    pub buy: &'a str,
    pub sell: &'a str,
    pub d: &'a str,
    pub chain: Option<&'a ChainId>,
}

/// Задан ли список валют хоть у одной биржи направления: только тогда у него есть маршрут. Ошибок нет.
pub fn applies(s: &crate::settings::store::Store, dir: &Direction) -> bool {
    [&dir.buy_on, &dir.sell_on].into_iter().any(|v| venue_quotes::is_set(s, &v.0))
}

/// Валюты пар направления: DEX — валюта сети, биржа — по подписи пары. Ошибки: основная валюта не задана; у площадки DEX она не валюта сети — цена обмена
/// читалась бы в другой валюте.
pub(super) fn names(core: &Core, s: &crate::settings::store::Store, dir: &Direction, d: &str) -> Result<(String, String), String> {
    let of = |v: &VenueId, cash: &Cash| {
        let cur = venue_quotes::name(s, At { venue: Some(&v.0), coin: None }, cash).map_err(|e| e.message)?;
        if cur != d && super::daily_venue::is_dex(core, &v.0) {
            return Err(format!("валюта площадки {} (venue.quote_asset) — {cur}, а не валюта сети {d}", v.0));
        }
        Ok(cur)
    };
    Ok((of(&dir.buy_on, &dir.buy_cash)?, of(&dir.sell_on, &dir.sell_cash)?))
}

/// Сеть вывода R у биржи продажи для контекста (О14): комиссия, минимум и максимум — в валюте сети. Маршрутов несколько — с самой низкой комиссией: отсев
/// (bound_in_parts.rs) вычитает её из верхней границы прибыли, и дороже настоящей она быть не может. None — продажа на DEX. Ошибок нет.
pub(super) fn out_in_net(all: &[Route], unit: &Unit) -> Option<CoinNetworkInfo> {
    let rows = all.iter().filter_map(|r| {
        let i = r.out.as_ref()?;
        let k = unit.rates.ratio(&i.venue, &i.asset.ticker).ok()?;
        let x = |sum: Option<Decimal>| sum.map(|sum| k.map_or(sum, |k| sum * k));
        let asset = Asset { ticker: unit.d().to_string(), ..i.asset.clone() };
        Some(CoinNetworkInfo { asset, withdraw_fee: x(i.withdraw_fee), withdraw_min: x(i.withdraw_min), withdraw_max: x(i.withdraw_max), ..i.clone() })
    });
    rows.min_by_key(|i| (i.withdraw_fee.is_none(), i.withdraw_fee))
}

/// Обмена валют бот ещё не делает (его включает пакет П7.5): план с обменом сделкой не становится — выручка осталась бы не в той валюте. None —
/// обмен плану не нужен. Ошибок нет.
pub fn unready(plan: &Calc) -> Option<String> {
    let r = plan.cash.as_ref()?.route.as_ref()?;
    let steps: Vec<String> = r.swaps().map(|x| format!("{} → {} на {}", x.give, x.take, name(&x.at.0))).collect();
    (!steps.is_empty()).then(|| format!("обмен выручки ещё не включён: возврат требует {} (решение 770)", steps.join(", ")))
}

/// Что делает: маршрут окончательного плана — в сам план (Calc.cash). Маршрут прямой и в валюте сети — план прежний. Плана денег у расчёта нет (валюты пар и есть
/// валюта сети, а возврат — другой), — он создаётся с теми же границами. Маршрутов несколько — тот, чья цена вошла в расчёт. Принимает: ядро, контекст,
/// расчёт. Ошибки: TooSmall — выручка по худшей цене меньше минимума обмена, вывода или депозита; Stop — цены маршрута или стакана уже нет.
pub(super) async fn attach(core: &Core, cx: &DirCtx, plan: &mut Calc) -> Result<(), Fail> {
    let (Some(routes), Some(unit)) = (&cx.cash, &cx.unit) else { return Ok(()) };
    let live = Live { core, src: None };
    let q = &plan.sell_quote;
    let fee: Decimal = q.costs.iter().filter(|c| !c.in_price && c.paid_in.is_none() && c.asset == cx.quote[1]).map(|c| c.amount).sum();
    let shared = live.shared(&cx.dir);
    let route = super::cash_route_cost::chosen(core, cx, routes, plan.proceeds - fee, shared).await?;
    let worst = match &plan.cash {
        Some(c) => c.own.sell_worst,
        None => live.worst(&cx.dir, true, plan.sell_qty, q.own_price().get())?,
    };
    if !shared && cx.b.info.is_some() {
        let low = super::ask::unit_px(worst, &cx.dir.sell_on, &cx.dir.sell_cash, cx.unit.as_ref())?;
        super::cash_route_cost::fits(core, cx, &route, plan.sell_qty * low.get() - fee).await?;
    }
    if plan.cash.is_none() {
        if route.swaps().next().is_none() && route.asset.ticker == unit.d() {
            return Ok(());
        }
        let own = OwnPlan { buy_worst: plan.own_buy_worst(), spend_max: plan.spend_max, spend_fee: plan.spend_fee, sell_worst: worst };
        plan.cash = Some(Box::new(CashPlan { own, route: None, unit: unit.clone() }));
    }
    if let Some(c) = plan.cash.as_mut() {
        c.route = Some(Box::new(route));
    }
    Ok(())
}

/// Что делает: все годные маршруты возврата, меньше обменов — раньше. Принимает: ядро, направление, его деньги, курсы расчёта. Ошибки: текст — почему не годится
/// ни одна валюта, по каждой.
pub fn find(core: &Core, dir: &Direction, m: &Money, unit: &Unit) -> Result<Vec<Route>, String> {
    let dex = |v: &VenueId| super::daily_venue::is_dex(core, &v.0);
    let (from_dex, to_dex) = (dex(&dir.sell_on), dex(&dir.buy_on));
    let mut all = match (from_dex, to_dex) {
        (true, _) => super::quotes::known(core, &dir.buy_on),
        (_, true) => super::quotes::known(core, &dir.sell_on),
        _ => {
            let there = super::quotes::known(core, &dir.buy_on);
            super::quotes::known(core, &dir.sell_on).into_iter().filter(|c| there.contains(c)).collect()
        }
    };
    // Валюта сети и валюты пары — первыми: их причина отказа человеку ближе.
    all.sort_by_key(|c| (c != m.d, c != m.sell && c != m.buy));
    let (mut good, mut bad) = (vec![], vec![]);
    for cur in all {
        match one(core, dir, m, unit, &cur, (from_dex, to_dex)) {
            Ok(r) => good.push(r),
            Err(why) => bad.push(format!("{cur} — {why}")),
        }
    }
    if good.is_empty() {
        let net = m.chain.map_or("по умолчанию".to_string(), |c| c.0.clone());
        let why = if bad.is_empty() { "общих валют у бирж нет".into() } else { bad.join("; ") };
        return Err(format!("выручку не вернуть {} → {} (сеть {net}): {why}", name(&dir.sell_on.0), name(&dir.buy_on.0)));
    }
    good.sort_by_key(|r| r.swaps().count());
    Ok(good)
}

/// Маршрут через одну валюту. Ошибки: чем она не годится.
fn one(core: &Core, dir: &Direction, m: &Money, unit: &Unit, cur: &str, (from_dex, to_dex): (bool, bool)) -> Result<Route, String> {
    if from_dex && cur != m.d {
        return Err("продажа на DEX — только за валюту сети".into());
    }
    let contract = super::registry_chains::cash_of(core, m.chain, cur)?;
    let asset = Asset { chain: m.chain.cloned(), ticker: cur.to_string(), contract: Some(contract) };
    let (sell, buy) = (&dir.sell_on, &dir.buy_on);
    let row = |v: &VenueId, out: bool| {
        unit.rates.ratio(v, cur).map_err(|no| no.to_string())?;
        let i = super::net_ready::cash_row(core, v, &asset, out)?;
        super::dirctx_venue::fresh(core, &i).map(|()| i)
    };
    let out = (!from_dex).then(|| row(sell, true)).transpose()?;
    let into = (!to_dex).then(|| row(buy, false)).transpose()?;
    let before = (!from_dex && m.sell != cur).then(|| on_pair(core, sell, m.sell, cur)).transpose()?;
    let after = match to_dex {
        true if cur != m.d => Some(on_wallet(core, buy, &asset, m.d)?),
        false if cur != m.buy => Some(on_pair(core, buy, cur, m.buy)?),
        _ => None,
    };
    let net = out.as_ref().or(into.as_ref()).map(|i| i.network.clone()).unwrap_or_default();
    Ok(Route { asset, net, out, into, before, after })
}

/// Пара обмена биржи — какая из двух сторон есть: торгуется, доступна через API, стакан в памяти свежий. Ошибки: чего нет.
fn on_pair(core: &Core, v: &VenueId, give: &str, take: &str) -> Result<Swap, String> {
    let s = &core.inner.deps.settings;
    let at = At { venue: Some(&v.0), coin: None };
    let main = venue_quotes::base(s, at).map_err(|e| e.message)?;
    let stale = s.integer("venue.book_stale_ms", at).map_err(|e| e.message)?;
    let what = format!("обмен {give} → {take} на {}", name(&v.0));
    let m = crate::market_rd!(core.inner.market);
    let sides = [(give, take, false), (take, give, true)];
    let found = sides.iter().find_map(|(b, q, buy)| Some((*b, *q, *buy, m.pair(v, b, &venue_quotes::label(&main, q))?)));
    let Some((base, quote, buy, p)) = found else {
        return Err(format!("{what}: пары у биржи нет"));
    };
    if !p.online || !(if buy { p.api_buy } else { p.api_sell }) || p.step_size <= Decimal::ZERO {
        return Err(format!("{what}: торги парой {base}/{quote} через API закрыты"));
    }
    if let Some(why) = &p.order_block {
        return Err(format!("{what}: {why}"));
    }
    let cash = venue_quotes::label(&main, quote);
    let rules = Box::new(p.clone());
    let book = super::ask::own_book(&m, v, base, &cash).ok_or_else(|| format!("{what}: стакана {base}/{quote} нет"))?;
    let now = chrono::Utc::now().timestamp_millis();
    let quiet = m.quiet_until(v, base, &cash).is_some_and(|until| until > now);
    if !quiet && now - book.at().timestamp_millis() > stale as i64 {
        return Err(format!("{what}: стакан {base}/{quote} старше {stale} мс"));
    }
    if book.best(if buy { Side::Buy } else { Side::Sell }).is_none() {
        return Err(format!("{what}: стакан {base}/{quote} пуст"));
    }
    Ok(Swap { at: v.clone(), give: give.into(), take: take.into(), how: How::Pair { base: base.into(), cash, buy, rules } })
}

/// Обмен R на валюту сети кошельком DEX: пулы монеты читаются, только если она — в промежуточных (К9). Ошибки: что настроить.
fn on_wallet(core: &Core, dex: &VenueId, asset: &Asset, d: &str) -> Result<Swap, String> {
    use super::intermediate::Intermediate as I;
    let known = matches!(super::intermediate::read(&core.inner.deps.settings, dex), I::On(list) if asset.contract.is_some_and(|a| list.contains(&a)));
    if !known {
        let t = &asset.ticker;
        return Err(format!("обмен {t} → {d} на кошельке: добавьте {t} в промежуточные монеты сети (dex.intermediate_tokens)"));
    }
    Ok(Swap { at: dex.clone(), give: asset.ticker.clone(), take: d.into(), how: How::Wallet(asset.clone()) })
}
