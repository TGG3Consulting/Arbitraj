//! Файл: venues/htx/sell_band.rs
//! Что делает: решение 521 — коридор продажи HTX по нажатию человека (контракт sell_band): лимитная продажа — не ниже
//! последняя сделка пары × slmgt; рыночная — не ниже последняя сделка × (1 − msormlt) (решение Тиграна 13.12.2026:
//! «рыночная — msormlt (поле market-symbols)»). SpotPairState.price_band HTX не трогается (вход не меняется).
//! Кто вызывает: mod.rs (контракт sell_band; ядро — только core/sell_band.rs, ручные кнопки).
//! Решение 688: и сам адаптер — после отказа биржи по цене (venues/band_sell.rs).
//! От чего зависит: symbols.rs (slmgt, msormlt пары), rest.rs (публичный GET), num.rs, ctx.rs, gateway/ref_one.rs,
//! gateway/sell_band.rs.
//! Настройки: venue.price_band_max_age_ms [htx] (необязательна: не задана — запрос на каждое нажатие).
//!
//! Официально (https://huobiapi.github.io/docs/spot/v1/en/):
//! - Get Market Symbols Setting (#get-market-symbols-setting): slmgt «sell-limit-must-greater-than», msormlt
//!   «market-sell-order-rate-must-less-than» (имена — список изменений 2022.03.02);
//! - FAQ Q6 (Trading): «the price limit is actually based on last trade price» — опора лимитного коридора — цена
//!   последней сделки (сверено на записи бота 12.12.2026: MCRT 0.0000615 = 0.000082 × slmgt 0.75);
//! - Get the Last Trade GET /market/trade?symbol= (#get-the-last-trade): «This endpoint returns the latest trade with
//!   its price, volume, and direction», ответ tick.data[] с полем price;
//! - лимит: «Only those endpoints marked with rate limit value» — у /market/trade своего числа нет: обычный
//!   ограничитель адаптера (rest.rs) и кэш с пределом возраста.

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

/// Путь последней сделки пары (документация — шапка).
const PATH: &str = "/market/trade";

/// Настройка: предел возраста последней цены (мс).
pub const MAX_AGE: &str = "venue.price_band_max_age_ms";

/// Последние цены пар (один адаптер HTX на процесс).
static LAST: RefOne<Decimal> = RefOne::new();

/// Что делает: коридор продажи пары сейчас. Принимает: окружение, справочник, пару. Возвращает: None — у пары
/// нет ни slmgt, ни msormlt; Some — границы. Ошибки: BadResponse — пары нет, ответ без цены; сбои — rest.rs.
pub async fn read(ctx: &Ctx, symbols: &Symbols, on: &Pair) -> GatewayResult<Option<SellBand>> {
    let r = symbols.rules(ctx, &on.ticker, on.cash())?;
    if r.slmgt.is_none() && r.msormlt.is_none() {
        return Ok(None);
    }
    let age = ctx.int(MAX_AGE).ok().map(Duration::from_millis);
    let sym = r.symbol.clone();
    let (last, ms) = LAST
        .get(&r.symbol, age, || async move {
            let tick = rest::public(ctx, PATH, vec![("symbol", sym)]).await?;
            last_price(&tick)
        })
        .await?;
    Ok(Some(band(last, r.slmgt, r.msormlt, &format!("HTX {} ({PATH}, {ms} мс назад)", r.symbol))))
}

/// Что делает: границы по последней цене и полям пары. Принимает: последнюю цену, slmgt, msormlt, текст источника.
/// Возвращает: SellBand. Ошибок нет.
pub fn band(last: Decimal, slmgt: Option<Decimal>, msormlt: Option<Decimal>, src: &str) -> SellBand {
    let limit_min = slmgt.map(|m| last * m);
    let market_min = msormlt.map(|m| last * (Decimal::ONE - m)).filter(|v| *v > Decimal::ZERO);
    SellBand {
        limit_min,
        market_min,
        note: format!(
            "{src}: последняя сделка {}; лимит ≥ × slmgt {}; рынок ≥ × (1 − msormlt {})",
            last.normalize(),
            slmgt.map_or("—".into(), |v| v.normalize().to_string()),
            msormlt.map_or("—".into(), |v| v.normalize().to_string())
        ),
        ..SellBand::default()
    }
}

/// Цена последней сделки из tick ответа /market/trade (tick.data[0].price). Ошибка BadResponse — нет цены > 0.
pub fn last_price(tick: &Value) -> GatewayResult<Decimal> {
    tick.get("data")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|t| t.get("price"))
        .and_then(num::to_dec)
        .filter(|p| *p > Decimal::ZERO)
        .ok_or_else(|| super::errors::bad("market/trade: нет цены последней сделки", &tick.to_string()))
}
