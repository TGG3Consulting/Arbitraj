//! Файл: core/sell_split.rs
//! Что делает: решение 661 (живая DEOD-528, 23.12.2026: лимит на всё встал на мусорную заявку по 0,000126 под нормальными
//! — биржа отказала) — хорошая часть продажи для ОДНОГО ордера: уровни стакана, где монета дешевле границы E × h,
//! отрезаются, верх продаётся лимитным IOC не ниже последнего годного уровня, хвост идёт в «Перегон».
//! • E — цена покупки монеты (sell_rest::cost); h — запас на обратную дорогу: keep перегона «отсюда → площадка покупки»
//!   (relay_reserve.rs), σ не измерена — 1 − stuck.relay_max_loss_pct / 100 (0 или не задан — отреза нет);
//! • отрез — только если хвост есть куда увезти и там он дороже, чем здесь, либо хвост — пыль; чего-то не посчитать —
//!   отреза нет, продажа прежняя. Худший уровень не ниже E — выход сразу, без лишних чтений.
//! Часть — параметр одного вызова sell::sell: в сделку, базу и продолжения не пишется, считается заново по стакану той
//! же котировки, под ходом очереди. Оценка хвоста — только для условия продажи, не деньги.
//! Кто вызывает: core/sell.rs, core/sell_here_ok.rs, core/sell_range_run.rs, core/manual_relay.rs, core/sale_preview.rs.
//! От чего зависит: sell_rest.rs, relay_part.rs, relay_here.rs (keep_back), relay.rs (possible), trade_ops.rs,
//! manual_price.rs (sold_cash), sell_turn_fresh.rs (settled), costs_quote.rs, dust.rs, gateway/frozen.rs.
//! Настройки: нет своих (stuck.mode, stuck.max_relays, stuck.relay_max_loss_pct — через relay.rs и relay_here.rs).

use std::future::{Future, ready};
use std::pin::Pin;

use rust_decimal::Decimal;

use crate::core::types::{Cash, OwnPx, PriceLevel, Quote, Side, Unit, UnitPx};
use crate::gateway::events::SpotPairState;

use super::deal::Deal;
use super::engine::Core;
use super::exec_book::Book;
use super::sell_rest::{Cost, cost};

/// Часть для одного ордера.
#[derive(Debug, Clone)]
pub struct Lot {
    /// Количество S (по шагу и пределам пары).
    pub qty: Decimal,
    /// Нижняя цена заявки — последний вошедший уровень. Решение 770: в валюте пары.
    pub price: OwnPx,
    /// Котировка S по тому же стакану.
    pub q: Quote,
    /// Выручка S чистыми.
    pub net: Decimal,
    /// Оценка остального (только для условия продажи).
    pub rest: Decimal,
    /// Хвост — пыль: (его количество, цена первого невошедшего уровня). Решение 770: в валюте пары.
    pub dust: Option<(Decimal, Decimal)>,
}

/// Решение об отрезе.
pub enum Cut {
    /// Дешёвых уровней нет — продаётся всё, как раньше.
    Whole,
    /// Дешёвые уровни есть (или не проверить), отреза нет — продаётся всё, как раньше.
    Kept,
    /// Все уровни дешевле границы.
    Nothing,
    /// Хорошая часть.
    Part(Box<Lot>),
}

/// Кто продаёт: автомат (нужен возможный «Перегон») или кнопка «Продать и перегнать» (цели проверяет она сама).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Auto,
    Button,
}

/// Чистый проход стакана от лучшего уровня. Принимает: уровни покупателей, количество, границу в цене стакана.
/// Возвращает: (набрано, цена последнего вошедшего, цена первого невошедшего из-за границы). Ошибок нет.
pub fn walk(
    bids: &[PriceLevel],
    q: Decimal,
    border: Decimal,
) -> (Decimal, Option<Decimal>, Option<Decimal>) {
    let (mut got, mut last) = (Decimal::ZERO, None);
    for l in bids.iter().filter(|l| l.qty > Decimal::ZERO) {
        if got >= q {
            break;
        }
        if l.price < border {
            return (got, last, Some(l.price));
        }
        got = (got + l.qty).min(q);
        last = Some(l.price);
    }
    (got, last, None)
}

/// Номер первой строки дешевле границы — той, на которой остановился `walk`. None — таких нет. Ошибок нет.
pub fn below(bids: &[PriceLevel], border: Decimal) -> Option<usize> {
    bids.iter().position(|l| l.qty > Decimal::ZERO && l.price < border)
}

/// Количество и цена заявки в пределах пары: самый глубокий уровень, где количество × цена и количество проходят
/// максимумы пары (0 или нет — предела нет), вниз до шага. Принимает: уровни, набранное, пару. None — нет такого.
pub fn fit(bids: &[PriceLevel], got: Decimal, p: &SpotPairState) -> Option<(Decimal, Decimal)> {
    let (mut sum, mut levels) = (Decimal::ZERO, vec![]);
    for l in bids.iter().filter(|l| l.price > Decimal::ZERO) {
        if sum >= got {
            break;
        }
        let from = sum;
        sum = (sum + l.qty).min(got);
        levels.push((l.price, from, sum));
    }
    let cap = |m: Option<Decimal>| m.filter(|x| *x > Decimal::ZERO);
    levels.into_iter().rev().find_map(|(price, from, to)| {
        let max = [cap(p.max_notional).map(|m| m / price), cap(p.max_qty)];
        let s = max.into_iter().flatten().fold(to, Decimal::min);
        let s = super::costs_quote::floor_step(s, Some(p));
        (s > from).then_some((s, price))
    })
}

/// Доля выручки после комиссии продажи k по котировке. None — не посчитать. Ошибок нет.
pub(super) fn share(core: &Core, deal: &Deal, q: &Quote) -> Option<Decimal> {
    // Решение 770: доля — в валюте, которой заплатят: комиссия у котировки в ней.
    let gross = q.fillable_qty * q.own_price().get();
    let (_, cash) = super::manual_price::sold_cash(core, deal, q, q.fillable_qty).ok()?;
    cash.checked_div(gross).filter(|k| *k > Decimal::ZERO)
}

/// Что делает: часть по стакану ЭТОЙ котировки (шапка). Звать после sell_fact::before, под ходом очереди. Сети нет.
/// Принимает: ядро, сделку, котировку продажи relay_part::qty(deal) с её стаканом, кто продаёт. Ошибок нет.
pub fn cut<'a>(
    core: &'a Core,
    deal: &'a Deal,
    quote: &'a (Decimal, Quote, Option<Book>),
    way: Way,
) -> Pin<Box<dyn Future<Output = Cut> + Send + 'a>> {
    let (Some(book), Cost::Per(e)) = (&quote.2, cost(core, deal)) else {
        return Box::pin(ready(Cut::Kept));
    };
    let q = super::relay_part::qty(deal);
    let worst = book.snap.unit().and_then(|b| b.deepest(Side::Sell, q)).map(UnitPx::get);
    let (Some(w), Some(k)) = (worst, share(core, deal, &quote.1)) else {
        return Box::pin(ready(Cut::Kept));
    };
    // Решение 770: уровень другой пары биржи меряют с её обменом домой.
    let k = super::sell_pair::share(core, deal, &quote.1, k);
    if w * k >= e {
        return Box::pin(ready(Cut::Whole));
    }
    Box::pin(async move {
        let Some(border) = super::relay_here::keep_back(core, deal).map(|h| e * h) else {
            return Cut::Kept;
        };
        if w * k >= border {
            return Cut::Whole;
        }
        // Решение 770: часть — по курсам этой же котировки.
        let unit = quote.1.raw.as_ref().and_then(|r| r.unit.clone()).or_else(|| super::cash_rate::unit_of_deal(core, deal));
        let one = part(core, deal, (book, super::sell_for::pair(deal, &quote.1)), (q, k, border), way, unit.as_ref()).await;
        one.unwrap_or(Cut::Kept)
    })
}

/// Тело cut, когда уровни ниже границы есть. Принимает: стакан и его пару, (количество, k, граница E × h), курсы котировки. None — отреза нет.
async fn part(
    core: &Core,
    deal: &Deal,
    (book, cash): (&Book, Cash),
    (q, k, border): (Decimal, Decimal, Decimal),
    way: Way,
    unit: Option<&Unit>,
) -> Option<Cut> {
    // Решение 770: граница — в валюте сети, правила пары и цена хвоста — в её валюте: одни и те же строки двумя ценами, порядок у них общий.
    let (bids, own) = (book.snap.unit()?, book.snap.own()?);
    let levels = bids.rows(Side::Sell);
    let (got, _, next) = walk(levels, q, border / k);
    let next = next.and_then(|_| below(levels, border / k)).and_then(|i| own.rows(Side::Sell).get(i)).map(|l| l.price);
    if got <= Decimal::ZERO {
        return Some(Cut::Nothing);
    }
    if got >= q || (way == Way::Auto && !super::relay::possible(core, deal)) {
        return None;
    }
    let a = deal.held_asset();
    let ticker = super::venue_ticker::ticker_on(core, a, &deal.at);
    let pair = crate::market_rd!(core.inner.market)
        .pair(&deal.at, &ticker, &cash)
        .cloned()?;
    let full = super::costs_quote::floor_step(got, Some(&pair));
    let (s, price) = fit(own.rows(Side::Sell), full, &pair)?;
    if super::dust::below_order(&pair, s, price) {
        return None;
    }
    let net = |x: Decimal| bids.walk(Side::Sell, x).1 * k;
    // Хорошие уровни сверх пределов пары — следующим кругом, по цене здесь.
    let (tail, below, later) = (deal.qty - full, net(q) - net(full), net(full) - net(s));
    let there = super::sell_rest::there(core, deal, tail, border).ok()?;
    let (rest, dust) = match (there, next) {
        (Some(v), _) if v > below => (v + later, None),
        (None, Some(p)) if super::dust::below_order(&pair, tail, p) => {
            (below + later, Some((tail, p)))
        }
        _ => return None,
    };
    let acc = super::dex_account::of(core, deal).ok()?;
    let mut one = deal.clone();
    one.qty = s;
    let (id, snap) = (Some(deal.id.as_str()), Some(book.clone()));
    // Решение 770: стакан — пары сделки; нижняя цена заявки — его же уровень в валюте пары, а не переведённый обратно.
    let floor = own.deepest(Side::Sell, s)?;
    let raw = super::trade_ops::sell_quote_unit(core, acc.as_ref(), &deal.at, a, &cash, s, id, snap, unit);
    let raw = Box::pin(raw).await.map(|(_, (net, q, book))| (net, q.by(unit), book));
    let raw = Box::pin(super::sell_turn_fresh::settled(core, &one, raw));
    let (net, q, _) = raw.await.ok()?;
    // Часть в другой паре — в тех же мерках, что и вся котировка (sell_pair.rs).
    let (net, q) = super::sell_pair::even(core, &one, &super::deal_cash::planned(deal), q, net)?;
    Some(Cut::Part(Box::new(Lot {
        qty: s,
        price: floor,
        q,
        net,
        rest,
        dust,
    })))
}
