//! Файл: core/deep_book_text.rs
//! Что делает: решение 751 — честный текст о глубине: «биржа показывает N строк; видно X из Y, остальное неизвестно», а не
//! убыток, посчитанный так, будто остальное стоит 0. Ноль за невидимое честен, только если стакан пришёл весь.
//! Кто вызывает: core/trade_ops.rs (text — причина «глубины не хватает»), core/relay_here.rs (unseen — алерт человеку),
//! core/sell.rs (source — строка хронологии), core/sale_preview.rs (last_row — подтверждение кнопки).
//! От чего зависит: deep_book.rs (slot), deep_book_mem.rs (View), relay_part.rs, notify/human.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cash, Side, VenueId};

use super::deal::Deal;
use super::deep_book_mem::View;
use super::engine::Core;
use super::exec_book::Book;

/// Что бот видел у биржи при последней нехватке. None — нехватки не было. Ошибок нет.
fn view(core: &Core, v: &VenueId, a: &Asset, cash: &Cash) -> Option<View> {
    let key = (v.clone(), super::venue_ticker::on_venue(core, a, v).ticker, cash.clone());
    super::deep_book::slot(core, &key, |s| s.view.clone())
}

/// Сколько строк видно и сколько просили. Ошибок нет.
fn rows(x: &View) -> String {
    let asked = x.asked.map_or(String::new(), |n| format!(" (просили {n})"));
    let why = x.why.as_ref().map_or(String::new(), |w| format!("; {w}"));
    let what = if x.whole { "стакан биржи весь:" } else { "биржа показывает" };
    format!("{what} {} строк{asked}{why}", x.rows)
}

/// Что делает: хвост причины «глубины не хватает». Принимает: ядро, биржу, монету ядра, валюту пары, сколько видно, сколько нужно.
/// Возвращает: текст. Ошибок нет.
pub(super) fn text(core: &Core, v: &VenueId, a: &Asset, cash: &Cash, seen: Decimal, qty: Decimal) -> String {
    match view(core, v, a, cash) {
        Some(x) if x.whole => rows(&x),
        Some(x) => format!("{}; видно {seen} из {qty}, остальное неизвестно", rows(&x)),
        None => format!("видно {seen} из {qty}"),
    }
}

/// Что делает: продаётся доступная часть (решение 528), а про остальное бот не знает — стакан биржи пришёл не весь. Принимает:
/// ядро, сделку под пределом части, выручку видимой части. Возвращает: текст вместо убытка; None — предела нет, часть решения
/// 661, DEX или стакан весь: число убытка честное. Ошибок нет.
pub(super) fn unseen(core: &Core, deal: &Deal, net: Option<Decimal>) -> Option<String> {
    if !super::relay_part::capped(deal) || super::relay_part::split(deal) {
        return None;
    }
    let x = view(core, &deal.at, deal.held_asset(), &super::deal_cash::sold_at(deal)).filter(|x| !x.whole)?;
    let seen = super::relay_part::qty(deal);
    let worst = net.filter(|_| seen < deal.qty && !super::sell_rest::is_rest(deal));
    // Решение 770: итог сделки — в валюте сети; снимка валют нет — подпись площадки.
    let show = |x: Decimal| deal.cash.as_ref().map_or_else(|| super::quote_unit::amount(core, &deal.at, x), |c| crate::notify::human::amount(x, &c.unit));
    let worst = worst.map_or(String::new(), |v| format!(" — убыток всей сделки не посчитать, он не больше {}", show(-deal.result_if(v))));
    Some(format!("{}; видно {} из {} {}, остальное неизвестно{worst}", rows(&x), seen.normalize(), deal.qty.normalize(), deal.held_asset().ticker))
}

/// Откуда стакан котировки, если он самый полный. None — обычный. Ошибок нет.
pub(super) fn source(b: Option<&Book>) -> Option<String> {
    let snap = &b?.snap;
    let (asked, book) = (snap.asked()?, snap.own()?);
    Some(format!("по полному стакану REST: {} строк, просили {}", book.rows(Side::Sell).len(), asked.rows))
}

/// Цена последней строки, до которой дойдёт продажа, и сколько строк в стакане — человеку до нажатия. `cur` — валюта цены, если она не валюта сети (решение 770). None — глубины нет.
pub(super) fn last_row(b: &Book, qty: Decimal, cur: Option<&str>) -> Option<String> {
    let book = b.snap.own()?;
    let price = book.deepest(Side::Sell, qty)?.get();
    let cur = cur.map_or(String::new(), |cur| format!(" {cur}"));
    Some(format!("Последняя нужная цена {}{cur}, в стакане {} строк", price.normalize(), book.rows(Side::Sell).len()))
}
