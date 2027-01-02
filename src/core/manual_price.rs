//! Price request for a held deal. Quotes and reads only; execution claims the live deal separately.
//! Решение 732: цель, где раньше нас продадут наши же сделки, оценивается после них (manual_price/near.rs).
//! Суммы целей и прошлых продаж — в единице учёта (ledger_rate.rs): деньги площадок в разных монетах не 1:1.
//! Решение 770: цена — за ту валюту, за которую сделка продаст на этой площадке (relay_target.rs legs), по курсам сделки; выбранная пара едет с ответом в перегон (cash).
use std::collections::HashMap;

use futures_util::future::join_all;
use rust_decimal::Decimal;

use super::cash_return_way::Miss;
use super::relay_target::Leg;
use super::{deal::Deal, engine::{Core, lk}};
use crate::core::types::{DexAccountId, Side, VenueId};
use crate::gateway::contract::LocalSellRules;

mod near;

pub struct Comparison {
    pub here: Result<Decimal, String>,
    pub targets: Vec<(VenueId, Result<Decimal, String>)>,
    pub skipped: Vec<String>,
    pub prior_cash: Decimal,
    pub here_rest_error: Option<String>,
    /// Решение 732: наши сделки, которые продадут на цели раньше, — строка человеку.
    pub near: HashMap<VenueId, String>,
    pub(super) routes: HashMap<VenueId, super::recovery_route::Route>,
    /// Сделка, какой она станет на цели: снимок валют, с которым цель посчитана (решение 770). Валюта одна — пусто.
    pub(super) then: HashMap<VenueId, Box<Deal>>,
    wallets: HashMap<VenueId, DexAccountId>,
}

impl Comparison {
    pub fn wallet_for(&self, venue: &VenueId) -> Option<&DexAccountId> {
        self.wallets.get(venue)
    }

    pub fn better_target(&self) -> Option<(&VenueId, Decimal)> {
        let here = self.here.as_ref().ok().copied();
        self.targets
            .iter()
            .filter_map(|(to, result)| {
                let value = *result.as_ref().ok()?;
                (value > Decimal::ZERO && here.is_none_or(|h| value > h)).then_some((to, value))
            })
            .max_by(|(a, x), (b, y)| x.cmp(y).then_with(|| b.0.cmp(&a.0)))
    }

    pub fn difference(&self, value: Decimal) -> Option<(Decimal, Option<Decimal>)> {
        let here = *self.here.as_ref().ok()?;
        let delta = value.checked_sub(here)?;
        let percent = if here > Decimal::ZERO {
            delta
                .checked_div(here)
                .and_then(|ratio| ratio.checked_mul(Decimal::ONE_HUNDRED))
        } else {
            None
        };
        Some((delta, percent))
    }
}

/// Compare the net proceeds of this deal's recorded sales plus its remaining tokens.
/// Each venue's own proceeds return together. No other deal's cash subsidizes the quote.
/// Все суммы — в валюте сети сделки (решения 516, 530): курса между стейблкоинами нет, конвертаций нет.
pub async fn compare(core: &Core, deal: &Deal, fresh_here: bool) -> Result<Comparison, String> {
    if deal.qty <= Decimal::ZERO {
        return Err("У сделки нет монет для продажи".into());
    }
    // quote_qty has already projected this deal's share without assigning funds.
    // Execution applies the normal allocation and verifies the amount before any order.
    let past = previous_cash(core, deal)?;
    let past = &past;
    let mut skipped = Vec::new();
    let mut choices = vec![(deal.at.clone(), deal.held_asset().clone(), here_leg(core, deal))];
    for asset in super::recovery_route::assets(core, deal) {
        let (targets, reasons) = super::manual_relay_targets::targets_for(core, deal, &asset);
        skipped.extend(reasons);
        for v in targets {
            let legs = super::relay_target::legs(core, deal, &v, &asset, super::cash_route::LOCKED);
            choices.extend(legs.into_iter().map(|leg| (v.clone(), asset.clone(), leg)));
        }
    }
    let quotes = join_all(choices.iter().map(|(venue, asset, leg)| async move {
        let wallet = super::manual_price_exec::wallet(core, deal, venue)?;
        let route = if *venue == deal.at {
            None
        } else {
            Some(super::recovery_route::Route::resolve(
                core, deal, venue, asset,
            )?)
        };
        let mut rest_error = None;
        let book = if fresh_here && route.is_none() {
            super::sale_preview::rest_book(core, deal)
                .await
                .unwrap_or_else(|e| {
                    rest_error = Some(e);
                    None
                })
        } else {
            None
        };
        let result =
            scenario_for(core, deal, asset, venue, wallet.as_ref(), past, book, true, leg).await;
        Ok::<_, String>((wallet, route, result, rest_error))
    }))
    .await;
    let mut here = Err("Нет котировки на месте".to_string());
    let mut here_rest_error = None;
    let mut wallets = HashMap::new();
    let mut routes = HashMap::new();
    let mut then = HashMap::new();
    let mut near = HashMap::new();
    let mut best = std::collections::BTreeMap::<String, Result<Decimal, String>>::new();
    for ((venue, _, leg), row) in choices.into_iter().zip(quotes) {
        let (wallet, route, result, rest) = row.unwrap_or_else(|e| (None, None, Err(e), None));
        let (result, said) = match result {
            Ok((v, said)) => (Ok(v), said),
            Err(e) => (Err(e), None),
        };
        if venue == deal.at {
            here = result;
            here_rest_error = rest;
        } else {
            if let Some(old) = best.get(&venue.0)
                && (result.is_err() || old.as_ref().ok() >= result.as_ref().ok())
            {
                continue;
            }
            if let Some(route) = route {
                routes.insert(venue.clone(), route);
            }
            match leg.then {
                Some(d) => then.insert(venue.clone(), d),
                None => then.remove(&venue),
            };
            best.insert(venue.0.clone(), result);
            match said {
                Some(t) => near.insert(venue.clone(), t),
                None => near.remove(&venue),
            };
        }
        if let Some(w) = wallet {
            wallets.insert(venue, w);
        }
    }
    let targets = best.into_iter().map(|(v, r)| (VenueId(v), r)).collect();
    Ok(Comparison {
        here,
        targets,
        skipped,
        here_rest_error,
        near,
        prior_cash: prior(deal, past)?,
        wallets,
        routes,
        then,
    })
}

/// Продажа там, где монета лежит: пара и курсы самой сделки. Ошибок нет.
fn here_leg(core: &Core, deal: &Deal) -> Leg {
    Leg { cash: super::deal_cash::sold_at(deal), unit: super::cash_rate::unit_of_deal(core, deal), ..Leg::default() }
}

/// Выручка прежних продаж в валюте сети. Снимка валют нет — сумма `past` как есть. Ошибки: нет K.
pub(super) fn prior(deal: &Deal, past: &[(VenueId, Decimal)]) -> Result<Decimal, String> {
    let Some(all) = super::cash_return_parts::money(deal) else {
        return Ok(past.iter().map(|(_, a)| *a).sum());
    };
    let mut sum = Decimal::ZERO;
    for m in all {
        sum += super::deal_cash::value_in(deal, &m.at, Some(&m.cur), m.amount).map_err(|no| no.to_string())?;
    }
    Ok(sum)
}

pub(super) fn previous_cash(core: &Core, deal: &Deal) -> Result<Vec<(VenueId, Decimal)>, String> {
    super::cash_return_parts::sell_venues(deal)
        .into_iter()
        .map(|venue| {
            let symbol = super::balance_sell_check::quote_of(core, &venue)?;
            let cash = super::cash_return_parts::amount_at(deal, &venue, Some(&symbol));
            Ok((venue, cash))
        })
        .collect()
}

pub(super) async fn scenario(
    core: &Core,
    deal: &Deal,
    venue: &VenueId,
    wallet: Option<&DexAccountId>,
    past: &[(VenueId, Decimal)],
    book: Option<super::exec_book::Book>,
    with_return: bool,
) -> Result<Decimal, String> {
    scenario_for(
        core,
        deal,
        deal.held_asset(),
        venue,
        wallet,
        past,
        book,
        with_return,
        &here_leg(core, deal),
    )
    .await
    .map(|(v, _)| v)
}

#[allow(clippy::too_many_arguments)]
async fn scenario_for(
    core: &Core,
    deal: &Deal,
    asset: &crate::core::types::Asset,
    venue: &VenueId,
    wallet: Option<&DexAccountId>,
    past: &[(VenueId, Decimal)],
    book: Option<super::exec_book::Book>,
    with_return: bool,
    leg: &Leg,
) -> Result<(Decimal, Option<String>), String> {
    let (deal, unit) = (leg.deal(deal), leg.unit.as_ref());
    let (qty, charges) = if *venue == deal.at {
        (deal.qty, vec![])
    } else {
        let (arrive, costs, _) = leg.arrival_by(core, (&deal.at, venue), asset, deal.qty, wallet).await?;
        (arrive, costs)
    };
    let ticker = super::venue_ticker::ticker_on(core, asset, venue);
    let pair = super::dirctx_venue::pair_rules(core, venue, &ticker, &leg.cash)?;
    let sell_qty = match &pair {
        Some(p) => {
            qty - qty
                .checked_rem(p.step_size)
                .ok_or("не удалось округлить объём продажи")?
        }
        None => qty,
    };
    if sell_qty <= Decimal::ZERO {
        return Err("остаток меньше шага продажи".into());
    }
    let mut ahead = near::around(core, deal, venue, asset);
    let (mut book, mut after) = (book, None);
    if let Some(x) = &ahead {
        match x.book(core, venue, asset, &leg.cash, sell_qty).await? {
            Some(b) => book = Some(b),
            None => after = x.dex(core, wallet, venue, asset, sell_qty, leg).await.transpose()?,
        }
        // DEX не посчитался после соседей — прежняя оценка, и о них не говорим.
        if book.is_none() && after.is_none() {
            ahead = None;
        }
    }
    let (adapter, (mut net, quote, book)) = match after {
        Some((net, quote)) => (None, (net, quote, None)),
        None => {
            let got = super::trade_ops::sell_quote_unit(
                core,
                wallet,
                venue,
                asset,
                &leg.cash,
                sell_qty,
                Some(&deal.id),
                book,
                unit,
            )
            .await;
            let (x, got) = got.map_err(|e| ahead.as_ref().map_or(e.message.clone(), |a| a.explain(&e.message)))?;
            (Some(x), got)
        }
    };
    if let (Some(book), Some(adapter)) = (book.as_ref(), adapter) {
        // Соседи продают раньше: крайняя цена нашей части — глубже на их монеты.
        let deep = sell_qty + ahead.as_ref().map_or(Decimal::ZERO, |a| a.off);
        let worst =
            super::worst::worst_of(venue, book, Side::Sell, deep).map_err(|e| e.message)?;
        super::costs_quote::order_limits(&venue.0, pair.as_ref(), sell_qty, worst.price.get())
            .map_err(|e| e.to_string())?;
        if let LocalSellRules::Rejected(reason) = adapter.local_sell_rules(&|| {
            let best_bid = book.snap.own()?.best(Side::Sell)?;
            let on = super::venue_ticker::on_venue(core, asset, venue);
            Some(super::ask::local_order(on, &leg.cash, sell_qty, worst.price, best_bid))
        }) {
            return Err(reason);
        }
    }
    for cost in charges
        .iter()
        .filter(|c| !c.in_price && !super::convert::in_coin(c, &asset.ticker))
    {
        net -= super::fills::usdt_in(core, &deal.at, &asset.ticker, quote.avg_price, cost, unit).await?;
    }
    // Решение 516: прошлые продажи — в валюте сети (её единица учёта), курса USDC↔USDT нет. BSC — сумма та же.
    net += prior(deal, past)?;
    if with_return {
        net = match paid_cash(core, venue, leg.d(), &quote, sell_qty)? {
            // Решение 770: каждая валюта выручки — и прежняя, и эта — возвращается сама.
            (cur @ Some(_), cash) => own_return_at(core, deal, venue, (cur, cash), net).await?,
            (None, cash) => net - settlement_cost(core, deal, venue, wallet, past, cash).await?,
        };
    }
    Ok((net, ahead.map(|a| a.text())))
}

/// Actual quote-currency cash available to withdraw. Other fees reduce PnL separately.
pub(super) fn sale_cash(
    core: &Core,
    venue: &VenueId,
    gross: Decimal,
    costs: &[crate::core::types::Cost],
) -> Result<Decimal, String> {
    let symbol = super::balance_sell_check::quote_of(core, venue)?;
    let fee: Decimal = costs
        .iter()
        .filter(|c| !c.in_price && c.paid_in.is_none() && c.asset == symbol)
        .map(|c| c.amount)
        .sum();
    Ok(gross - fee)
}

/// Деньги, которыми заплатят за `qty` монет по этой котировке, за вычетом комиссии ими же, и их валюта (решение 770): переведённая котировка — валюта пары; перевода
/// не было — валюта сети; снимка валют у сделки нет (None) — основная валюта площадки, как sale_cash. Ошибки: как у sale_cash.
pub fn sold_cash(core: &Core, deal: &Deal, q: &crate::core::types::Quote, qty: Decimal) -> Result<(Option<String>, Decimal), String> {
    paid_cash(core, &deal.at, deal.cash.as_ref().map(|c| c.unit.as_str()), q, qty)
}

/// То же на любой площадке; `d` — валюта сети (None — снимка валют у сделки нет). Ошибки: как у sale_cash.
pub(super) fn paid_cash(core: &Core, venue: &VenueId, d: Option<&str>, q: &crate::core::types::Quote, qty: Decimal) -> Result<(Option<String>, Decimal), String> {
    let (cur, costs) = match (&q.raw, d) {
        (Some(raw), _) => (raw.cur.as_str(), &raw.costs),
        (None, Some(d)) => (d, &q.costs),
        (None, None) => return sale_cash(core, venue, qty * q.avg_price, &q.costs).map(|x| (None, x)),
    };
    let fee: Decimal = costs.iter().filter(|c| !c.in_price && c.paid_in.is_none() && c.asset == cur).map(|c| c.amount).sum();
    Ok((Some(cur.to_string()), qty * q.own_price().get() - fee))
}

pub(super) fn needs_individual_return(core: &Core, deal: &Deal) -> bool {
    deal.group
        .as_ref()
        .is_some_and(|g| g.left || super::coin_group_left::recorded(core, deal))
        && super::cash_return_deal::wanted(core, deal)
}

/// Net incremental exit proceeds. Earlier sale proceeds and trading fees are already booked.
/// Apply only the still-unpaid return cost, once for each actual venue and split.
pub(super) async fn individual_value(
    core: &Core,
    deal: &Deal,
    venue: &VenueId,
    net: Decimal,
    cash: Decimal,
) -> Result<Decimal, String> {
    let past = previous_cash(core, deal)?;
    let wallet = super::manual_price_exec::wallet(core, deal, venue)?;
    let cost = settlement_cost(core, deal, venue, wallet.as_ref(), &past, cash)
        .await
        .map_err(|e| format!("стоимость отдельного возврата USDT неизвестна: {e}"))?;
    Ok(net - cost)
}

/// То же у продажи отдельной сделки здесь по котировке `q` (решение 770): возврат считается по каждой валюте выручки отдельно — и прежних продаж, и этой. Снимка валют нет —
/// individual_value. Принимает: ядро, сделку, котировку, количество, выручку чистыми. Ошибки: как там.
pub async fn own_return(core: &Core, deal: &Deal, q: &crate::core::types::Quote, qty: Decimal, net: Decimal) -> Result<Decimal, String> {
    // Другая пара биржи (sell_pair.rs) — перед ордером: к узлу ни одного вопроса.
    let quiet = !super::sell_for::one_pair(deal, &super::sell_for::pair(deal, q), &super::deal_cash::planned(deal));
    own_return_as(core, deal, &deal.at, sold_cash(core, deal, q, qty)?, net, quiet).await
}

/// То же у продажи на площадке `at`, за которую заплатят `cash` валюты `cur` (цель перегона). Ошибки: как там.
pub(super) async fn own_return_at(core: &Core, deal: &Deal, at: &VenueId, paid: (Option<String>, Decimal), net: Decimal) -> Result<Decimal, String> {
    own_return_as(core, deal, at, paid, net, false).await
}

/// То же; `quiet` — путь домой только из памяти (cash_return_way.rs price). Ошибки: как там.
async fn own_return_as(core: &Core, deal: &Deal, at: &VenueId, (cur, cash): (Option<String>, Decimal), net: Decimal, quiet: bool) -> Result<Decimal, String> {
    let Some(cur) = cur else { return individual_value(core, deal, at, net, cash).await };
    let Some(mut all) = super::cash_return_parts::money(deal) else {
        // Прежняя продажа — на площадке, которой нет в снимке: она была до него, в основной валюте. Эта — тоже в ней: считаем, как до снимка.
        let main = super::deal_cash::name(deal, at, &crate::core::types::Cash::Base);
        if main.is_some_and(|m| m == cur) {
            return individual_value(core, deal, at, net, cash).await;
        }
        return Err("стоимость отдельного возврата неизвестна: валюта прежней продажи в сделке не записана".into());
    };
    let own = cur.clone();
    match all.iter_mut().find(|m| m.at == *at && m.cur == cur) {
        Some(m) => m.amount += cash,
        None => all.push(super::cash_return_parts::Money { at: at.clone(), cur, amount: cash }),
    }
    let wallet = super::manual_price_exec::wallet(core, deal, at)?;
    let no = |e: String| format!("стоимость отдельного возврата выручки неизвестна: {e}");
    let mut cost = Decimal::ZERO;
    for m in all {
        // Прежняя выручка этой же биржи в другой валюте: мала — вывод не состоится, она останется на месте и затрат не даст.
        let old = m.at == *at && m.cur != own;
        match returns(core, deal, wallet.as_ref(), vec![(m.at.clone(), Some(m.cur.clone()), m.amount)], quiet).await {
            Ok(x) => cost += x,
            Err(Miss::Small(why)) if old => stays(core, deal, &m, &why),
            Err(e) => return Err(no(e.text())),
        }
    }
    Ok(net - cost)
}

/// О каких оставшихся суммах уже сказано: сделка и валюта. Котировка считается на каждый тик, строка нужна одна.
static TOLD: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<(String, String)>>> = std::sync::LazyLock::new(Default::default);

/// Прежняя выручка мала для возврата: одна строка журнала на сделку и валюту; котировка записи не ждёт. Ошибок нет.
fn stays(core: &Core, deal: &Deal, m: &super::cash_return_parts::Money, why: &str) {
    if !lk(&TOLD).insert((deal.id.clone(), m.cur.clone())) {
        return;
    }
    let text = format!(
        "{}: прежняя выручка {} {} останется на {} — для возврата мала ({why}); затраты её возврата в оценку продажи не вошли",
        deal.id, m.amount.normalize(), m.cur, crate::notify::human::venue(&m.at.0)
    );
    let (core, at) = (core.clone(), m.at.clone());
    tokio::spawn(async move { core.inner.deps.log(crate::storage::journal::Level::Info, "core.usdt_return", Some(&at.0), text, None).await });
}

async fn settlement_cost(
    core: &Core,
    deal: &Deal,
    venue: &VenueId,
    wallet: Option<&DexAccountId>,
    past: &[(VenueId, Decimal)],
    cash: Decimal,
) -> Result<Decimal, String> {
    let parts = return_amounts(past, venue, cash).into_iter().map(|(v, x)| (v, None, x)).collect();
    returns(core, deal, wallet, parts, false).await.map_err(Miss::text)
}

/// Во что обойдётся вернуть выручку: (место, валюта, сумма). Валюта None — основная валюта площадки, как до решения 770.
async fn returns(core: &Core, deal: &Deal, wallet: Option<&DexAccountId>, parts: Vec<(VenueId, Option<String>, Decimal)>, quiet: bool) -> Result<Decimal, Miss> {
    let mut total = Decimal::ZERO;
    let unit = super::cash_rate::unit_of_deal(core, deal);
    for (from, cur, budget) in parts {
        let cur = cur.as_deref();
        if budget <= Decimal::ZERO {
            continue;
        }
        if from == deal.direction.buy_on {
            // Решение 770: деньги дома, но не в валюте покупки — обмен на месте; прочее дома ничего не стоит.
            if let Some(cost) = Box::pin(super::cash_return_way::price(core, deal, &from, (cur, budget), wallet, quiet)).await {
                total += cost?;
            }
            continue;
        }
        if let Some(reason) =
            super::cash_return_deal::return_block(core, deal, &from, &deal.direction.buy_on)
        {
            return Err(Miss::Other(reason));
        }
        // Automatic close of a detached deal creates one ordinary withdrawal.
        // Only a still-grouped close can split the aggregate before its first send.
        let active_group = deal.group.as_ref().is_some_and(|g| !g.left)
            && !super::coin_group_left::recorded(core, deal);
        // Решения 533, 770: деньги сделки биржа ↔ биржа — по сети сделки (cex_net::of_deal).
        let own = super::cex_net::Own::Coin(super::cex_net::of_deal(&core.inner.deps.settings, deal));
        let cargo = super::cash_return::Cargo { own, cur };
        let parts = if active_group {
            super::coin_group_flush::return_parts(core, &from, &deal.direction.buy_on, budget, cargo)
                .1
        } else {
            vec![(from, budget)]
        };
        for (from, amount) in parts {
            // Решение 770: выручка не в валюте сети — маршрут части, с обменами (cash_return_way.rs).
            if let Some(cost) = Box::pin(super::cash_return_way::price(core, deal, &from, (cur, amount), wallet, quiet)).await {
                total += cost?;
                continue;
            }
            total += super::cash_return_quote::cost(
                core,
                &from,
                &deal.direction.buy_on,
                wallet,
                amount,
                cargo,
                unit.as_ref(),
            )
            .await
            // Снимка валют нет — причина прежняя, мала ли сумма, не важно.
            .map_err(|e| Miss::of(e, cur.is_some() && super::cash_return_quote::too_small(core, &from, &deal.direction.buy_on, amount, cargo)))?;
        }
    }
    Ok(total)
}

/// A second fill on the same venue pays one withdrawal fee; fills elsewhere settle separately.
fn return_amounts(
    past: &[(VenueId, Decimal)],
    venue: &VenueId,
    cash: Decimal,
) -> Vec<(VenueId, Decimal)> {
    let mut parts = past.to_vec();
    if let Some((_, prior)) = parts.iter_mut().find(|(v, _)| v == venue) {
        *prior += cash;
    } else {
        parts.push((venue.clone(), cash));
    }
    parts
}

#[cfg(test)]
mod tests;
