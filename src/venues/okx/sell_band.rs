//! Файл: venues/okx/sell_band.rs
//! Что делает: решение 521 — коридор продажи OKX по нажатию человека (контракт sell_band): лимитная продажа — не ниже
//! sellLmt (GET /api/v5/public/price-limit, разбор — price_band.rs parse); рыночная — исполнение не ниже лучший bid ×
//! 0,95 (справка OKX, решение Тиграна 13.12.2026). SpotPairState.price_band OKX остаётся None (вход не меняется).
//! Кто вызывает: mod.rs (контракт sell_band; ядро — только core/sell_band.rs, ручные кнопки).
//! От чего зависит: price_band.rs (parse), symbols.rs (instId), rest.rs, ctx.rs, gateway/ref_one.rs,
//! gateway/sell_band.rs.
//! Настройки: venue.price_band_max_age_ms [okx] (необязательна: не задана — запрос на каждое нажатие).
//!
//! Официально:
//! - https://www.okx.com/docs-v5/en/ «Public Data → REST API → Get limit price»: «Retrieve the highest buy limit and
//!   lowest sell limit of the instrument», «Rate Limit: 20 requests per 2 seconds», «Rate limit rule: IP»; sellLmt
//!   «Lowest sell limit», enabled «Whether price limit is effective»;
//! - https://www.okx.com/en-us/help/iii-price-limit-rules (Spot, market order price protection): «Sell orders: Your
//!   order is cancelled if the estimated filled price is lower than best bid price × 0.95.»

use std::time::Duration;

use rust_decimal::Decimal;

use crate::core::types::Pair;
use crate::gateway::errors::GatewayResult;
use crate::gateway::price_band::PriceBand;
use crate::gateway::ref_one::RefOne;
use crate::gateway::sell_band::SellBand;

use super::ctx::Ctx;
use super::symbols::Symbols;
use super::rest;

/// Путь границ цены (документация — шапка).
const PATH: &str = "/api/v5/public/price-limit";

/// Настройка: предел возраста ответа (мс).
pub const MAX_AGE: &str = "venue.price_band_max_age_ms";

/// Рыночная продажа: доля ниже лучшего bid — «best bid price × 0.95» справки OKX (шапка) = 1 − 0.05. Число —
/// из официальной справки, в API его нет (решение Тиграна 13.12.2026).
pub fn market_below_best() -> Decimal {
    Decimal::new(5, 2)
}

/// Ответы price-limit по instId.
static LIMITS: RefOne<Option<PriceBand>> = RefOne::new();

/// Что делает: коридор продажи пары сейчас. Принимает: окружение, справочник, пару. Возвращает: Some — границы
/// (enabled = false — только рыночная граница от лучшего bid). Ошибки: BadResponse — пары нет, ответ не разобран;
/// сбои — rest.rs.
pub async fn read(ctx: &Ctx, symbols: &Symbols, on: &Pair) -> GatewayResult<Option<SellBand>> {
    let r = symbols.rules(ctx, &on.ticker, on.cash())?;
    let age = ctx.int(MAX_AGE).ok().map(Duration::from_millis);
    let inst = r.symbol.clone();
    let (band, ms) = LIMITS
        .get(&r.symbol, age, || async move {
            let data = rest::public(ctx, PATH, vec![("instId", inst.clone())]).await?;
            super::price_band::parse(rest::first(&data, PATH)?, &inst)
        })
        .await?;
    Ok(Some(of(band, &format!("OKX {} ({PATH}, {ms} мс назад)", r.symbol))))
}

/// Что делает: SellBand из ответа price-limit. Принимает: разобранный PriceBand (None — enabled false), текст.
/// Возвращает: SellBand. Ошибок нет.
pub fn of(band: Option<PriceBand>, src: &str) -> SellBand {
    let limit_min = band.as_ref().and_then(|b| b.sell_min);
    SellBand {
        limit_min,
        market_below_best: Some(market_below_best()),
        note: format!(
            "{src}: sellLmt {}; рынок ≥ лучший bid × 0.95 (справка OKX)",
            limit_min.map_or("нет (enabled false или пусто)".into(), |v| v.normalize().to_string())
        ),
        ..SellBand::default()
    }
}
