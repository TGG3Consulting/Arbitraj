//! Файл: core/gas_low.rs
//! Что делает: решение 602 (Р4 критики) — низ цены монеты газа сети в валюте учёта, по которому наименьший газ обмена
//! DEX (gateway/rate_bound.rs DexBound.gas) вычитается из верха прибыли: наименьший лучший ask среди бирж, у которых
//! расчёт берёт цену газа (DirCtx.cex; convert.rs price_of — средняя покупки нужного количества ≥ лучшего ask). 0 — не
//! вычитать: у какой-то из этих бирж цены в памяти нет, сделка идёт самой монетой газа (convert.rs to_usdt берёт цену
//! сделки, не биржи), тикер газа не задан.
//! Кто вызывает: core/sieve_more.rs, core/size_topup.rs.
//! От чего зависит: core/{dirctx, gas_ticker, market_read}.rs.
//! Настройки: через gas_ticker.rs — dex.gas_ticker [площадка DEX].

use rust_decimal::Decimal;

use crate::core::types::{Cash, Side, UnitPx, VenueId};

use super::dirctx::DirCtx;
use super::engine::Core;

/// Что делает: газ (монет газа сети) в валюте учёта, не больше того, что вычтет расчёт. Принимает: ядро, контекст,
/// площадку DEX, газ. Возвращает: 0 — не вычитать (см. шапку). Ошибок нет.
pub fn usd(core: &Core, cx: &DirCtx, dex: &VenueId, gas: Decimal) -> Decimal {
    gas.max(Decimal::ZERO)
        .checked_mul(price(core, cx, dex))
        .unwrap_or_default()
}

/// Что делает: низ курса монеты газа сети. Принимает: ядро, контекст, площадку DEX. Возвращает: 0 — газ не вычитать
/// (см. шапку). Ошибок нет.
pub fn price(core: &Core, cx: &DirCtx, dex: &VenueId) -> Decimal {
    let Ok(ticker) = super::gas_ticker::for_venue(core, dex) else {
        return Decimal::ZERO;
    };
    let own = cx.a.ticker == ticker || cx.b.ticker == ticker || cx.dir.asset.ticker == ticker;
    if own {
        return Decimal::ZERO;
    }
    let market = crate::market_rd!(core.inner.market);
    let asks = cx.cex.iter().map(|v| super::ask::unit_best(&market, v, &ticker, &Cash::Base, Side::Buy, cx.unit.as_ref()).map(UnitPx::get));
    low(asks).unwrap_or_default()
}

/// Наименьшая цена; None — цен нет, хоть одной нет в памяти или она не больше нуля. Ошибок нет.
pub fn low(asks: impl Iterator<Item = Option<Decimal>>) -> Option<Decimal> {
    let mut out: Option<Decimal> = None;
    for a in asks {
        let a = a.filter(|x| *x > Decimal::ZERO)?;
        out = Some(out.map_or(a, |o| o.min(a)));
    }
    out
}
