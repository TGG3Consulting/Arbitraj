//! Файл: venues/bsc_dex/pools/universe_fresh.rs
//! Что делает: решение 669 — курсы монет предотбора (universe_prices.rs) по графу вселенной. Курс учился у первого подключённого пула
//! и менялся, только когда находился пул ещё денежнее: подорожавшая монета считалась по старой цене, и её пулы спали. Перед каждым
//! кругом перепроверки курс каждой монеты графа берётся заново — тем же счётом, что у баз кругов (bases_liquid.rs price: худший из
//! первых пулов, на сумме порога предотбора). Монеты вне графа сохраняют прежний курс. Граф не готов — всё прежнее.
//! Счёт — в потоке счёта ярусом Background, узел не спрашивается (decimals якоря известны).
//! Кто вызывает: pools/universe_asleep.rs. От чего зависит: universe_link.rs (quoting_of), quote/{cpu, usd_anchor, usd_path, bases_liquid,
//! cycle_rate}.rs, graph_read.rs. Настройки: dex.min_pool_liquidity_usd [площадка DEX].

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::gateway::errors::GatewayResult;
use crate::gateway::urgency::{Urgency, scope};

use super::super::parts::Parts;
use super::super::parts_universe::Universe;
use super::super::quote::bases_liquid::Liquid;
use super::super::quote::cycle_rate::Rates;
use super::super::quote::usd_path::Ladder;
use super::super::quote::{Quoting, cpu, usd_anchor};
use super::graph_read;
use super::universe_prices::Prices;

/// Обновить курсы (см. шапку). Ошибок нет.
pub async fn renew(p: &Parts, u: &Universe) {
    let q = p.quoting_of(u, u.own.load(Ordering::Acquire));
    let (ctx, prices) = (q.ctx.clone(), u.prices.clone());
    let work = Box::pin(async move { rates(&q, &prices).await });
    if let Ok(list) = scope(Urgency::Background, cpu::run(&ctx, work)).await {
        list.into_iter().for_each(|(t, x)| u.prices.renew(t, x));
    }
}

/// Курсы монет графа. Ошибки: NotConfigured (якорь, порог, пределы), StaleData — граф не готов.
async fn rates(q: &Quoting, prices: &Prices) -> GatewayResult<Vec<(Address, Decimal)>> {
    let ctx = &q.ctx;
    let min = ctx.dec("dex.min_pool_liquidity_usd")?;
    let anchor = usd_anchor::of(q).await?;
    let (g, _) = graph_read::graph_for(ctx, &q.reg, &q.tokens, anchor.dec)?;
    let ladder = Ladder::new(ctx, &g, anchor.token)?;
    let liquid = Liquid::new(ctx, &g, &ladder);
    let sides = Rates::new_split(&g, &q.reg);
    let coins: HashSet<Address> = (0..g.len()).flat_map(|i| [g.edge(i).a, g.edge(i).b]).collect();
    let one = |t: Address| {
        let dec = q.tokens.decimals_known(t)?;
        let amount = prices.get(&t).and_then(|x| min.checked_div(x)).unwrap_or(Decimal::ONE);
        let (x, _) = liquid.price(ctx, (&g, &sides, &ladder), anchor.dec, (t, dec, amount), true)?;
        (x > Decimal::ZERO).then_some((t, x))
    };
    Ok(coins.into_iter().filter(|t| *t != anchor.token).filter_map(one).collect())
}
