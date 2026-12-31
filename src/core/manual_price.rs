//! Price request for a held deal. Quotes and reads only; execution claims the live deal separately.
//! Решение 732: цель, где раньше нас продадут наши же сделки, оценивается после них (manual_price/near.rs).
//! Суммы целей и прошлых продаж — в единице учёта (ledger_rate.rs): деньги площадок в разных монетах не 1:1.
use std::collections::HashMap;

use futures_util::future::join_all;
use rust_decimal::Decimal;

use super::cash_return_way::Miss;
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
    let mut choices = vec![(deal.at.clone(), deal.held_asset().clone())];
    for asset in super::recovery_route::assets(core, deal) {
        let (targets, reasons) = super::manual_relay_targets::targets_for(core, deal, &asset);
        skipped.extend(reasons);
        choices.extend(targets.into_iter().map(|v| (v, asset.clone())));
    }
    let quotes = join_all(choices.iter().map(|(venue, asset)| async move {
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
            scenario_for(core, deal, asset, venue, wallet.as_ref(), past, book, true).await;
        Ok::<_, String>((wallet, route, result, rest_error))
    }))
    .await;
    let mut here = Err("Нет котировки на месте".to_string());
    let mut here_rest_error = None;
    let mut wallets = HashMap::new();
    let mut routes = HashMap::new();
    let mut near = HashMap::new();
    let mut best = std::collections::BTreeMap::<String, Result<Decimal, String>>::new();
    for ((venue, _), row) in choices.into_iter().zip(quotes) {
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
        prior_cash: past.iter().map(|(_, a)| *a).sum(),
        wallets,
        routes,
    })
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
) -> Result<(Decimal, Option<String>), String> {
    let (qty, charges) = if *venue == deal.at {
        (deal.qty, vec![])
    } else {
        let (arrive, costs, _) =
            super::relay_value::arrival(core, &deal.at, venue, asset, deal.qty, wallet).await?;
        (arrive, costs)
    };
    let ticker = super::venue_ticker::ticker_on(core, asset, venue);
    let pair = super::dirctx_venue::pair_rules(core, venue, &ticker, &crate::core::types::Cash::Base)?;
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
        match x.book(core, venue, asset, sell_qty).await? {
            Some(b) => book = Some(b),
            None => after = x.dex(core, wallet, venue, asset, sell_qty).await.transpose()?,
        }
        // DEX не посчитался после соседей — прежняя оценка, и о них не говорим.
        if book.is_none() && after.is_none() {
            ahead = None;
        }
    }
    let (adapter, (mut net, quote, book)) = match after {
        Some((net, quote)) => (None, (net, quote, None)),
        None => {
            let got = super::trade_ops::sell_quote_source(
                core,
                wallet,
                venue,
                asset,
                &crate::core::types::Cash::Base,
                sell_qty,
                Some(&deal.id),
                book,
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
            Some(super::ask::local_order(on, &crate::core::types::Cash::Base, sell_qty, worst.price, best_bid))
        }) {
            return Err(reason);
        }
    }
    let unit = super::cash_rate::unit_of_deal(core, deal);
    for cost in charges
        .iter()
        .filter(|c| !c.in_price && !super::convert::in_coin(c, &asset.ticker))
    {
        net -= super::fills::usdt_in(core, &deal.at, &asset.ticker, quote.avg_price, cost, unit.as_ref()).await?;
    }
    // Решение 516: прошлые продажи — в валюте сети (её единица учёта), курса USDC↔USDT нет. BSC — сумма та же.
    net += past.iter().map(|(_, a)| *a).sum::<Decimal>();
    if with_return {
        let cash = sale_cash(core, venue, sell_qty * quote.avg_price, &quote.costs)?;
        net -= settlement_cost(core, deal, venue, wallet, past, cash).await?;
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
    let (cur, costs) = match (&q.raw, &deal.cash) {
        (Some(raw), _) => (&raw.cur, &raw.costs),
        (None, Some(cash)) => (&cash.unit, &q.costs),
        (None, None) => return sale_cash(core, &deal.at, qty * q.avg_price, &q.costs).map(|x| (None, x)),
    };
    let fee: Decimal = costs.iter().filter(|c| !c.in_price && c.paid_in.is_none() && c.asset == *cur).map(|c| c.amount).sum();
    Ok((Some(cur.clone()), qty * q.own_price().get() - fee))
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
    let (cur, cash) = sold_cash(core, deal, q, qty)?;
    let Some(cur) = cur else { return individual_value(core, deal, &deal.at, net, cash).await };
    let Some(mut all) = super::cash_return_parts::money(deal) else {
        // Прежняя продажа — на площадке, которой нет в снимке: она была до него, в основной валюте. Эта — тоже в ней: считаем, как до снимка.
        let main = super::deal_cash::name(deal, &deal.at, &crate::core::types::Cash::Base);
        if main.is_some_and(|m| m == cur) {
            return individual_value(core, deal, &deal.at, net, cash).await;
        }
        return Err("стоимость отдельного возврата неизвестна: валюта прежней продажи в сделке не записана".into());
    };
    let own = cur.clone();
    match all.iter_mut().find(|m| m.at == deal.at && m.cur == cur) {
        Some(m) => m.amount += cash,
        None => all.push(super::cash_return_parts::Money { at: deal.at.clone(), cur, amount: cash }),
    }
    let wallet = super::manual_price_exec::wallet(core, deal, &deal.at)?;
    let no = |e: String| format!("стоимость отдельного возврата выручки неизвестна: {e}");
    let mut cost = Decimal::ZERO;
    for m in all {
        // Прежняя выручка этой же биржи в другой валюте: мала — вывод не состоится, она останется на месте и затрат не даст.
        let old = m.at == deal.at && m.cur != own;
        match returns(core, deal, wallet.as_ref(), vec![(m.at.clone(), Some(m.cur.clone()), m.amount)]).await {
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
    returns(core, deal, wallet, parts).await.map_err(Miss::text)
}

/// Во что обойдётся вернуть выручку: (место, валюта, сумма). Валюта None — основная валюта площадки, как до решения 770.
async fn returns(core: &Core, deal: &Deal, wallet: Option<&DexAccountId>, parts: Vec<(VenueId, Option<String>, Decimal)>) -> Result<Decimal, Miss> {
    let mut total = Decimal::ZERO;
    let unit = super::cash_rate::unit_of_deal(core, deal);
    for (from, cur, budget) in parts {
        let cur = cur.as_deref();
        if budget <= Decimal::ZERO {
            continue;
        }
        if from == deal.direction.buy_on {
            // Решение 770: деньги дома, но не в валюте покупки — обмен на месте; прочее дома ничего не стоит.
            if let Some(cost) = Box::pin(super::cash_return_way::price(core, deal, &from, (cur, budget), wallet)).await {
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
            if let Some(cost) = Box::pin(super::cash_return_way::price(core, deal, &from, (cur, amount), wallet)).await {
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
