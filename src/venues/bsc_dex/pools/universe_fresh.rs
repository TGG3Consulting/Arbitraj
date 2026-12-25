//! Файл: venues/bsc_dex/pools/universe_fresh.rs
//! Что делает: решение 669 — курсы монет предотбора (universe_prices.rs) по графу вселенной. Курс учился у первого подключённого пула
//! и менялся, только когда находился пул ещё денежнее: подорожавшая монета считалась по старой цене, и её пулы спали. Перед каждым
//! кругом перепроверки курс каждой монеты графа, у которой есть путь к якорю, берётся заново на сумме порога предотбора.
//!
//! Один пул с кривой ценой курса не двигает: выходы через разные первые пулы ставятся по порядку, и берётся тот, на котором
//! набирается половина их общей глубины (middle). Чтобы сдвинуть курс, кривым пулам нужна половина денег монеты. Наименьший выход,
//! как у прибыли круга (usd_path.rs to_anchor), здесь не годится: один мелкий пул занизил бы курс, и пулы монеты снова уснули бы.
//! Монеты без пути сохраняют прежний курс. Граф не готов — всё прежнее.
//! Счёт — в потоке счёта ярусом Background, узел не спрашивается (decimals якоря известны).
//! Кто вызывает: pools/universe_asleep.rs. От чего зависит: universe_link.rs (quoting_of), quote/{cpu, usd_anchor, usd_path,
//! cycle_rate}.rs, graph_read.rs, num.rs. Настройки: dex.min_pool_liquidity_usd [площадка DEX].

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::gateway::errors::GatewayResult;
use crate::gateway::urgency::{Urgency, scope};

use super::super::num;
use super::super::parts::Parts;
use super::super::parts_universe::Universe;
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

/// Курсы монет графа и общая глубина первых пулов каждой (USD). Ошибки: NotConfigured (якорь, порог, пределы), StaleData — граф не
/// готов.
async fn rates(q: &Quoting, prices: &Prices) -> GatewayResult<Vec<(Address, (Decimal, Decimal))>> {
    let ctx = &q.ctx;
    let min = ctx.dec("dex.min_pool_liquidity_usd")?;
    let anchor = usd_anchor::of(q).await?;
    let (g, _) = graph_read::graph_for(ctx, &q.reg, &q.tokens, anchor.dec)?;
    let ladder = Ladder::new(ctx, &g, anchor.token)?;
    let sides = Rates::new_split(&g, &q.reg);
    let coins: HashSet<Address> = (0..g.len()).flat_map(|i| [g.edge(i).a, g.edge(i).b]).collect();
    let one = |t: Address| {
        let dec = q.tokens.decimals_known(t)?;
        let amount = prices.get(&t).and_then(|x| min.checked_div(x)).unwrap_or(Decimal::ONE);
        let units = num::to_units(amount, dec).filter(|u| !u.is_zero())?;
        let (out, depth) = middle(ladder.each(ctx, &g, &sides, (t, units)))?;
        let x = num::to_decimal(out, anchor.dec)?.checked_div(num::to_decimal(units, dec)?)?;
        (x > Decimal::ZERO).then_some((t, (x, depth)))
    };
    Ok(coins.into_iter().filter(|t| *t != anchor.token).filter_map(one).collect())
}

/// Выход, на котором набирается половина общей глубины (см. шапку), и сама общая глубина; глубин нет — средний по порядку и 0.
/// None — выходов нет. Ошибок нет.
fn middle(mut list: Vec<(U256, Decimal)>) -> Option<(U256, Decimal)> {
    let depth = list.iter().map(|x| x.1).sum();
    if list.iter().all(|x| x.1.is_zero()) {
        list.iter_mut().for_each(|x| x.1 = Decimal::ONE);
    }
    list.sort();
    let total: Decimal = list.iter().map(|x| x.1).sum();
    let mut sum = Decimal::ZERO;
    list.into_iter()
        .find(|x| {
            sum += x.1;
            sum * Decimal::TWO >= total
        })
        .map(|x| (x.0, depth))
}
