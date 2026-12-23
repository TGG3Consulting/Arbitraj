//! Файл: venues/bsc_dex/quote/rate_uni.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §4, таблица A6) — сумма пробы (налоги, сверка с квотером, крючки,
//! проба прохода, подбор стороны) во встречном токене пула:
//! - окружение рынка (Ctx.universe = нет) — прежний quote/rate.rs from_usdt без изменений (под сторожем Т8);
//! - окружение вселенной (Ctx.universe = да): from_usdt; нет прямого пула «встречный — расчётная монета» — по курсу §4
//!   через ликвидную монету сети (bases_liquid.rs list): расчётная → ликвидная (from_usdt) → встречный (лучший пул пары
//!   ликвидная — встречный, quote/rate.rs best_in: только достоверные и не спящие пулы); из ликвидных — наименьшая сумма
//!   (осторожно). Без этого монета вселенной без пула к расчётной монете не проверялась бы никогда (круг ждёт налогов).
//!
//! Кто вызывает: check/{taxes_one, quoter_verdict, pass_probe, hooks_probe}.rs, quote/side_fit.rs.
//! От чего зависит: quote/{rate, bases_liquid}.rs, pools/registry.rs, ctx.rs.
//! Настройки: через bases_liquid — dex.native_wrapped, dex_dex.proceeds_token [площадка DEX]; dex.v2_fee_pct (pool_quote).

use alloy_primitives::{Address, U256};

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::pools::registry::Registry;
use super::{bases_liquid, rate};

/// Что делает: сумма пробы `amount` (единицы расчётной монеты `usdt`) в единицах встречного токена `quote` (см. шапку).
/// Ошибки: как from_usdt (NoRoute — ни прямого пула, ни пути через ликвидную монету).
pub fn probe(ctx: &Ctx, reg: &Registry, usdt: Address, quote: Address, amount: U256) -> GatewayResult<U256> {
    let direct = rate::from_usdt(ctx, reg, usdt, quote, amount);
    if !ctx.universe || direct.is_ok() {
        return direct;
    }
    let mut best: Option<U256> = None;
    for l in bases_liquid::list(ctx, usdt).into_iter().filter(|l| *l != usdt && *l != quote) {
        let Ok(mid) = rate::from_usdt(ctx, reg, usdt, l, amount) else { continue };
        let Ok(out) = rate::best_in(ctx, &rate::bridge_pools(reg, l, quote), quote, l, mid) else { continue };
        best = Some(best.map_or(out, |b| b.min(out)));
    }
    best.map_or(direct, Ok)
}
