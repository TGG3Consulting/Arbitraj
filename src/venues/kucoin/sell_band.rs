//! Файл: venues/kucoin/sell_band.rs
//! Что делает: решение 521 — коридор продажи KuCoin по нажатию человека (контракт sell_band): priceLimitRate пары
//! (GET /api/v2/symbols, уже в справочнике — запросов нет) — исполнение не ниже лучший bid × (1 − priceLimitRate) и для
//! лимитной, и для рыночной продажи (решение Тиграна 13.12.2026: «KuCoin — priceLimitRate по доке»). Лучший bid
//! берёт ядро из свежего стакана. SpotPairState.price_band KuCoin остаётся None (вход не меняется).
//! Кто вызывает: mod.rs (контракт sell_band; ядро — только core/sell_band.rs).
//! От чего зависит: symbols.rs (price_limit_rate), ctx.rs, gateway/sell_band.rs.
//! Настройки: нет.
//!
//! Официально: https://www.kucoin.com/docs-new/rest/spot-trading/market-data/get-all-symbols — priceLimitRate
//! «Threshold for price protection»; https://www.kucoin.com/docs-new/rest/spot-trading/orders/add-order — защита цены:
//! «whether deviation between the price corresponding to the transaction depth and the spread exceeds the threshold»
//! (лимитный — «directly cancelled», рыночный — «partially execute»).

use crate::core::types::Pair;
use crate::gateway::errors::GatewayResult;
use crate::gateway::sell_band::SellBand;

use super::ctx::Ctx;
use super::symbols::Symbols;

/// Что делает: коридор продажи пары. Принимает: окружение, справочник, пару. Возвращает: None — priceLimitRate нет;
/// Some — доли от лучшего bid. Ошибки: BadResponse — пары нет в справочнике.
pub fn read(ctx: &Ctx, symbols: &Symbols, on: &Pair) -> GatewayResult<Option<SellBand>> {
    let r = symbols.rules(ctx, &on.ticker, on.cash())?;
    Ok(r.price_limit_rate.map(|x| SellBand {
        limit_below_best: Some(x),
        market_below_best: Some(x),
        note: format!(
            "KuCoin {}: priceLimitRate {} — исполнение не ниже лучший bid × (1 − {})",
            r.symbol,
            x.normalize(),
            x.normalize()
        ),
        ..SellBand::default()
    }))
}
