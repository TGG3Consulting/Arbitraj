//! Файл: venues/bitget/sell_band.rs
//! Что делает: решение 521 — коридор продажи Bitget по нажатию человека (контракт sell_band): лимитная продажа — не
//! ниже lastPr тикера × (1 − sellLimitPriceRatio) (решение Тиграна 13.12.2026: «current price» = lastPr). Рыночной
//! границы в документации нет. SpotPairState.price_band Bitget остаётся None (вход не меняется).
//! Кто вызывает: mod.rs (контракт sell_band; ядро — только core/sell_band.rs).
//! Решение 688: и сам адаптер — после отказа биржи по цене без числа (venues/band_sell.rs). Опора — https://www.bitget.com/support/
//! articles/12560603895918: «last traded price»; справка 12560603895830 называет index price (docs/TASKS.md).
//! От чего зависит: symbols.rs (sell_ratio), rest.rs, num.rs, ctx.rs, gateway/ref_one.rs, gateway/sell_band.rs.
//! Настройки: venue.price_band_max_age_ms [bitget] (необязательна: не задана — запрос на каждое нажатие).
//!
//! Официально:
//! - GET /api/v2/spot/public/symbols (https://www.bitget.com/api-doc/spot/market/Get-Symbols): sellLimitPriceRatio —
//!   предел отклонения цены продажи от «current price»;
//! - GET /api/v2/spot/market/tickers?symbol= (https://www.bitget.com/api-doc/spot/market/Get-Tickers): «Rate limit:
//!   20 times/1s (IP)», data[].lastPr «Last price».

use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::Pair;
use crate::gateway::errors::GatewayResult;
use crate::gateway::ref_one::RefOne;
use crate::gateway::sell_band::SellBand;

use super::ctx::Ctx;
use super::symbols::Symbols;
use super::{num, rest};

/// Путь тикера (документация — шапка).
const PATH: &str = "/api/v2/spot/market/tickers";

/// Настройка: предел возраста последней цены (мс).
pub const MAX_AGE: &str = "venue.price_band_max_age_ms";

/// Последние цены пар.
static LAST: RefOne<Decimal> = RefOne::new();

/// Что делает: коридор продажи пары. Принимает: окружение, справочник, пару. Возвращает: None — sellLimitPriceRatio
/// нет; Some — граница. Ошибки: BadResponse — пары нет, нет lastPr; сбои — rest.rs.
pub async fn read(ctx: &Ctx, symbols: &Symbols, on: &Pair) -> GatewayResult<Option<SellBand>> {
    let r = symbols.rules(ctx, &on.ticker, on.cash())?;
    let Some(ratio) = r.sell_ratio else {
        return Ok(None);
    };
    let age = ctx.int(MAX_AGE).ok().map(Duration::from_millis);
    let sym = r.symbol.clone();
    let (last, ms) = LAST
        .get(&r.symbol, age, || async move {
            let data = rest::public(ctx, PATH, vec![("symbol", sym)]).await?;
            last_price(&data)
        })
        .await?;
    Ok(Some(band(last, ratio, &format!("Bitget {} ({PATH}, {ms} мс назад)", r.symbol))))
}

/// Что делает: граница по lastPr и sellLimitPriceRatio. Принимает: lastPr, долю, текст источника. Возвращает: SellBand.
/// Ошибок нет.
pub fn band(last: Decimal, ratio: Decimal, src: &str) -> SellBand {
    SellBand {
        limit_min: Some(last * (Decimal::ONE - ratio)).filter(|v| *v > Decimal::ZERO),
        note: format!(
            "{src}: lastPr {} × (1 − sellLimitPriceRatio {})",
            last.normalize(),
            ratio.normalize()
        ),
        ..SellBand::default()
    }
}

/// lastPr первой строки data. Ошибка BadResponse — нет цены больше нуля.
pub fn last_price(data: &Value) -> GatewayResult<Decimal> {
    data.as_array()
        .and_then(|a| a.first())
        .and_then(|t| t.get("lastPr"))
        .and_then(num::to_dec)
        .filter(|p| *p > Decimal::ZERO)
        .ok_or_else(|| super::errors::bad("tickers: нет lastPr", &data.to_string()))
}
