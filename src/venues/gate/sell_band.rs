//! Файл: venues/gate/sell_band.rs
//! Что делает: решение 521 — коридор продажи Gate по нажатию человека (контракт sell_band): лимитная продажа — не ниже
//! средняя цена сделок за последние 2 минуты × (1 − down_rate) (решение Тиграна 13.12.2026; down_rate пары —
//! справочник CurrencyPair). Как считать «среднюю» (по объёму или простую), справка не говорит — берётся строже из двух
//! (большая), вопрос — docs/TASKS.md. Сделок за 2 минуты нет — граница не считается (None). Рыночной границы в
//! документации нет. SpotPairState.price_band Gate остаётся None (вход не меняется).
//! Кто вызывает: mod.rs (контракт sell_band; ядро — только core/sell_band.rs).
//! Решение 688: и сам адаптер — после отказа биржи по цене (venues/band_sell.rs).
//! От чего зависит: symbols.rs (down_rate), rest.rs, num.rs, ctx.rs, gateway/ref_one.rs, gateway/sell_band.rs.
//! Настройки: venue.price_band_max_age_ms [gate] (необязательна: не задана — запрос на каждое нажатие).
//!
//! Официально:
//! - https://www.gate.com/help/trade/spot/17244: «Sell Limit: Order Price ≥ Average Fill Price of the Past 2 Minutes ×
//!   (1 – x%)»;
//! - CurrencyPair (https://www.gate.com/docs/developers/apiv4/en/, github.com/gate/gateapi-go docs/CurrencyPair.md):
//!   down_rate «Maximum Quote Decline Percentage» (в записи бота — доли: BTC_USDT «0.08»);
//! - GET /spot/trades (Market trades): currency_pair, limit «max 1000», from / to «Start / End timestamp» (секунды);
//!   публичные эндпоинты — «200r/10s per endpoint».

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

/// Путь сделок пары (документация — шапка).
const PATH: &str = "/spot/trades";

/// Окно «Past 2 Minutes» справки (секунды) — число из официальной справки Gate (шапка).
const WINDOW_S: i64 = 120;

/// Настройка: предел возраста средней цены (мс).
pub const MAX_AGE: &str = "venue.price_band_max_age_ms";

/// Средние цены пар (None — сделок за окно нет).
static AVG: RefOne<Option<Decimal>> = RefOne::new();

/// Что делает: коридор продажи пары. Принимает: окружение, справочник, пару. Возвращает: None — down_rate нет или
/// сделок за 2 минуты нет; Some — граница. Ошибки: BadResponse — пары нет, ответ не массив; сбои — rest.rs.
pub async fn read(ctx: &Ctx, symbols: &Symbols, on: &Pair) -> GatewayResult<Option<SellBand>> {
    let r = symbols.rules(ctx, &on.ticker, on.cash())?;
    let Some(rate) = r.down_rate else {
        return Ok(None);
    };
    let age = ctx.int(MAX_AGE).ok().map(Duration::from_millis);
    let sym = r.symbol.clone();
    let (avg, ms) = AVG
        .get(&r.symbol, age, || async move {
            let to = chrono::Utc::now().timestamp();
            let q = vec![
                ("currency_pair", sym),
                ("from", (to - WINDOW_S).to_string()),
                ("to", to.to_string()),
                ("limit", "1000".to_string()),
            ];
            average(&rest::public(ctx, PATH, q).await?)
        })
        .await?;
    Ok(avg.map(|a| band(a, rate, &format!("Gate {} ({PATH}, {ms} мс назад)", r.symbol))))
}

/// Что делает: граница по средней цене и down_rate. Ошибок нет.
pub fn band(avg: Decimal, rate: Decimal, src: &str) -> SellBand {
    SellBand {
        limit_min: Some(avg * (Decimal::ONE - rate)).filter(|v| *v > Decimal::ZERO),
        note: format!(
            "{src}: средняя цена сделок за 2 мин {} × (1 − down_rate {})",
            avg.round_dp(12).normalize(),
            rate.normalize()
        ),
        ..SellBand::default()
    }
}

/// Что делает: средняя цена сделок ответа — строже (больше) из простой и взвешенной по объёму. Возвращает: None —
/// сделок нет. Ошибка BadResponse — ответ не массив.
pub fn average(v: &Value) -> GatewayResult<Option<Decimal>> {
    let list = v
        .as_array()
        .ok_or_else(|| super::errors::bad("spot/trades: ответ не массив", &v.to_string()))?;
    let (mut n, mut sum, mut qty, mut val) = (0u32, Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    for t in list {
        let (Some(p), Some(a)) = (
            t.get("price").and_then(num::to_dec),
            t.get("amount").and_then(num::to_dec),
        ) else {
            continue;
        };
        n += 1;
        sum += p;
        qty += a;
        val += p * a;
    }
    if n == 0 {
        return Ok(None);
    }
    let simple = sum / Decimal::from(n);
    let vwap = if qty > Decimal::ZERO { val / qty } else { simple };
    Ok(Some(simple.max(vwap)))
}
