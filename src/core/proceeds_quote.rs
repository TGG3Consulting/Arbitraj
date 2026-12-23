//! Файл: core/proceeds_quote.rs
//! Что делает: решение 571 — оценка обмена выручки (C1 автомата design 5.3; вынесено из proceeds_deal.rs): q = min(копилка,
//! свободный баланс базы кошелька; меньше — журнал «на кошельке меньше копилки», меняется сколько есть); котировка
//! Venue::dex_convert_quote по графу вселенной в валюту настройки; окупаемость: out − газ > 0 и газ ≤ out ×
//! dex_dex.convert_gas_max_pct / 100, иначе копится с текстом «окупится от ≈ газ × 100 / доля».
//! Кто вызывает: core/proceeds_deal.rs (run).
//! От чего зависит: proceeds_pot.rs (Pot), proceeds_convert.rs (Cfg, tell), venue_ticker.rs (balance_key), gateway
//! (cycle_balance — решение 579, этап 3; dex_convert_quote).
//! Настройки: через Cfg — dex_dex.proceeds_token, dex_dex.convert_gas_max_pct.

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::{Asset, Quote};
use crate::gateway::contract::Venue;

use super::engine::Core;
use super::proceeds_convert::{Cfg, tell};
use super::proceeds_pot::Pot;

/// Оценка: сумма, выход, газ (валюта), котировка, валюта.
pub type Ready = (Decimal, Decimal, Decimal, Quote, Asset);

/// Что делает: C1 (см. шапку). Принимает: ядро, копилку, настройки, адаптер кошелька. Возвращает: Ready. Ошибки: причина
/// «копится: …».
pub async fn assess(core: &Core, p: &Pot, cfg: &Cfg, x: &Arc<dyn Venue>) -> Result<Ready, String> {
    let total = p.total().0;
    // Решение 579, этап 3 (Б5): баланс DEX ↔ DEX по адресу базы (balance_key), не по тикеру списка рынка.
    let have = match x.cycle_balance(&super::venue_ticker::balance_key(core, &p.base, &p.venue)).await {
        Ok(Some(b)) => b.free,
        Ok(None) => return Err(format!("копится: нет строки {} в балансах кошелька", p.base.ticker)),
        Err(e) => return Err(format!("копится: баланс не прочитан — {}", e.message)),
    };
    let q = total.min(have);
    if q <= Decimal::ZERO {
        return Err(format!("копится: на кошельке нет {}", p.base.ticker));
    }
    let cur = Asset { chain: p.base.chain.clone(), ticker: cfg.ticker.clone(), contract: Some(cfg.token) };
    let quote = x
        .dex_convert_quote(&cur, &p.base, q)
        .await
        .map_err(|e| format!("копится: котировка обмена — {}", e.message))?;
    let out = quote.fillable_qty.min(q) * quote.avg_price;
    let costs: Vec<_> = quote.costs.iter().filter(|c| !c.in_price).collect();
    if costs.iter().any(|c| c.asset != cfg.ticker) {
        return Err("копится: затраты котировки обмена не в валюте выручки".into());
    }
    let gas: Decimal = costs.iter().map(|c| c.amount).sum();
    payback(out, gas, cfg.gas_max_pct).map_err(|from| {
        format!(
            "копится: {q} {} ≈ {} {}, газ обмена ≈ {} — окупится от ≈ {} (dex_dex.convert_gas_max_pct)",
            p.base.ticker,
            out.round_dp(4),
            cfg.ticker,
            gas.round_dp(4),
            from.round_dp(2)
        )
    })?;
    if q < total {
        let t = format!("на кошельке меньше копилки на {} {} — меняется сколько есть", total - q, p.base.ticker);
        tell(core, &p.venue, &p.id(), t);
    }
    Ok((q, out, gas, quote, cur))
}

/// Что делает: окупаемость обмена. Принимает: выход, газ (валюта), долю %. Возвращает: Ok — окупается; Err(с какой
/// суммы выхода окупится = газ × 100 / доля). Ошибок сверх Err нет.
pub fn payback(out: Decimal, gas: Decimal, pct: Decimal) -> Result<(), Decimal> {
    if out - gas > Decimal::ZERO && gas * Decimal::ONE_HUNDRED <= out * pct {
        Ok(())
    } else {
        Err(gas * Decimal::ONE_HUNDRED / pct)
    }
}
