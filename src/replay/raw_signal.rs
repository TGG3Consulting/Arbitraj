//! Файл: replay/raw_signal.rs
//! Что делает: цены направления биржа → биржа для сигнала без живого ядра (офлайн-обвязка core/prices.rs compare для
//! двух бирж с одной котируемой монетой): опорная цена — лучший ask биржи A (prices.rs for_books, первая ветка);
//! объём сравнения = money.max_per_trade_usd (решение 242: venue_dir::rule — биржа покупки, тип «биржа → биржа») /
//! опорная цена; котировки сторон — gateway/frozen.rs FrozenBook::price (та же формула, что у живой котировки бирж) по
//! стакану из журнала и ставке тейкера из журнала; объём не влез — обе стороны на меньшую глубину (prices.rs:262-268);
//! процент комиссий — как prices.rs fee_usdt + quoted_prices (функции приватны — формула повторена здесь).
//! План комиссии стороны — как venues/bingx/book.rs:185-195 и venues/mexc/book.rs:193-199 (заданы внутри freeze).
//! Не воспроизводится (явная причина вместо цены): signal.probe_usd задан (floor_of требует ядро), разные котируемые
//! монеты (денежный круг), биржа без плана комиссии в прогоне.
//! Кто вызывает: replay/raw_run.rs.
//! От чего зависит: core (market_state, signal, venue_dir, signal_probe, types), gateway/frozen.rs, settings.
//! Настройки: venue.quote_asset, money.max_per_trade_usd, signal.probe_usd.

use rust_decimal::Decimal;

use crate::core::market_state::MarketState;
use crate::core::signal::Prices;
use crate::core::types::{Asset, CostKind, Direction, Quote, Side, VenueId};
use crate::core::{signal_probe, venue_dir};
use crate::gateway::contract::VenueKind;
use crate::gateway::frozen::{BookFee, FrozenBook};
use crate::settings::read::At;
use crate::settings::store::Store;

/// Сторона направления: биржа, тикер на ней, ставка тейкера.
pub struct SideIn<'a> {
    pub venue: &'a VenueId,
    pub ticker: &'a str,
    pub fee: Result<Decimal, String>,
}

/// Что делает: план комиссии тейкера стороны (как book.rs адаптера). Принимает: биржу, ставку, сторону, тикер,
/// котируемую монету. Возвращает: план. Ошибки: биржа без плана в прогоне.
fn plan(
    venue: &str,
    rate: Decimal,
    side: Side,
    ticker: &str,
    quote: &str,
) -> Result<BookFee, String> {
    match venue {
        // bingx/book.rs:185-195: покупка — в монете от количества, продажа — в котируемой от суммы.
        "bingx" => Ok(BookFee::in_received(rate, side, ticker, quote)),
        // mexc/book.rs:193-199: от суммы, в котируемой монете.
        "mexc" => Ok(BookFee {
            rate,
            per_coin: false,
            asset: quote.to_string(),
            paid_in: None,
        }),
        v => Err(format!("{v}: план комиссии в прогоне не задан")),
    }
}

/// Что делает: котировка стороны по стакану журнала. Принимает: рынок, сторону, Buy/Sell, котируемую, объём.
/// Возвращает: Quote. Ошибки: стакана нет, ставки нет, плана нет.
fn quote(m: &MarketState, s: &SideIn, side: Side, q: &str, qty: Decimal) -> Result<Quote, String> {
    let book = m
        .book_raw(s.venue, s.ticker, &crate::core::types::Cash::Base)
        .ok_or_else(|| format!("{}: стакана {} нет", s.venue.0, s.ticker))?
        .clone();
    let rate = s.fee.clone()?;
    let fb = FrozenBook {
        venue: s.venue.clone(),
        asset: Asset {
            ticker: s.ticker.to_string(),
            chain: None,
            contract: None,
        },
        side,
        taken_at: book.received_at,
        fee: plan(&s.venue.0, rate, side, s.ticker, q)?,
        book,
    };
    Ok(fb.price(qty))
}

/// Что делает: комиссии котировки не в цене, в котируемой монете (как prices.rs fee_usdt). Ошибки: другая валюта.
fn fee_quote(q: &Quote, quote: &str) -> Result<Decimal, String> {
    let mut sum = Decimal::ZERO;
    for c in q
        .costs
        .iter()
        .filter(|c| !c.in_price && matches!(c.kind, CostKind::TradeFee | CostKind::PoolFee))
    {
        sum += if c.asset == quote {
            c.amount
        } else if c.asset == q.asset.ticker {
            c.amount * q.avg_price
        } else {
            return Err(format!(
                "{}: комиссия в {} — в грубом спреде не пересчитывается",
                q.venue.0, c.asset
            ));
        };
    }
    Ok(sum)
}

/// Что делает: цены направления. Принимает: настройки, рынок, направление, стороны A и B. Возвращает: Prices.
/// Ошибки: текст причины (как у бота: нет опорной цены, не задан лимит, нет объёма; или «не воспроизводится»).
pub fn prices(
    s: &Store,
    m: &MarketState,
    dir: &Direction,
    a: &SideIn,
    b: &SideIn,
) -> Result<Prices, String> {
    let at = |v: &VenueId| {
        s.text(
            "venue.quote_asset",
            At {
                venue: Some(&v.0),
                coin: None,
            },
        )
        .map_err(|e| e.message)
    };
    let (qa_t, qb_t) = (at(a.venue)?, at(b.venue)?);
    if qa_t != qb_t {
        return Err(format!(
            "не воспроизводится: котируемые монеты разные ({qa_t} / {qb_t})"
        ));
    }
    let ref_price = m
        .best_raw(a.venue, a.ticker, &crate::core::types::Cash::Base, Side::Buy)
        .filter(|p| *p > Decimal::ZERO)
        .ok_or("нет опорной цены: стакан монеты не пришёл ни с одной биржи")?;
    let vd = venue_dir::rule(dir, Some(VenueKind::Cex), Some(VenueKind::Cex));
    let at_a = At {
        venue: Some(&dir.buy_on.0),
        coin: None,
    };
    let usd = s
        .decimal_dir("money.max_per_trade_usd", vd, at_a)
        .map_err(|e| e.message)?;
    if signal_probe::probe_usd(s, vd, at_a)?.is_some() {
        return Err(
            "не воспроизводится: signal.probe_usd задан (signal_probe.rs floor_of требует ядро)"
                .into(),
        );
    }
    let want = usd / ref_price;
    let mut qa = quote(m, a, Side::Buy, &qa_t, want)?;
    let mut qb = quote(m, b, Side::Sell, &qb_t, want)?;
    let qty = qa.fillable_qty.min(qb.fillable_qty);
    if qty <= Decimal::ZERO {
        return Err(format!(
            "нет исполнимого объёма: покупка {} / продажа {}",
            qa.fillable_qty, qb.fillable_qty
        ));
    }
    if qty < want {
        qa = quote(m, a, Side::Buy, &qa_t, qty)?;
        qb = quote(m, b, Side::Sell, &qb_t, qty)?;
    }
    let fees = fee_quote(&qa, &qa_t)? + fee_quote(&qb, &qb_t)?;
    let notional = qa.avg_price * qty;
    Ok(Prices {
        buy: qa.avg_price,
        sell: qb.avg_price,
        venue_sale: None,
        fees_pct: if notional.is_zero() {
            Decimal::ZERO
        } else {
            fees / notional * Decimal::ONE_HUNDRED
        },
        qty,
        buy_at: qa.at,
        sell_at: qb.at,
    })
}
