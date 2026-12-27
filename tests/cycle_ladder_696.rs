//! Файл: tests/cycle_ladder_696.rs
//! Что проверяет: решение 696 — курс монеты без пути к расчётной через ближайшую ликвидную (quote/bases_liquid.rs via, to_anchor) даёт то же,
//! что прежние лестницы: по одной на каждую ликвидную монету, построенные заранее на весь граф. Прежний расчёт повторён здесь (fn old_*) тем
//! кодом, что был до 696, на открытых частях usd_path.rs.
//!
//! Записано: 6291 пара Uniswap V2 Ethereum (tests/data/universe_rate_640). Условное: dex.route_max_hops = 1 и 2 — чтобы монета доставала до
//! WETH, USDC или DAI, но не до USDT; сумма — одна монета.
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_rate_common}.

mod route_common;
mod universe_rate_common;

use std::collections::BTreeSet;

use alloy_primitives::{Address, U256, address};
use serde_json::json;

use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::graph::{self, Graph};
use arb::venues::bsc_dex::quote::bases_liquid::{Liquid, Via, list, remember_hubs};
use arb::venues::bsc_dex::quote::cycle_rate::Rates;
use arb::venues::bsc_dex::quote::usd_path::Ladder;
use universe_rate_common::{USDT, WETH, scene, set};

const USDC: Address = address!("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48");
const DAI: Address = address!("0x6b175474e89094c44da98b954eedeac495271d0f");

/// Лестницы ликвидных монет прохода, как до 696.
fn old_ladders(c: &Ctx, g: &Graph, anchor: &Ladder) -> Vec<(Address, Ladder)> {
    let near = list(c, anchor.anchor).into_iter().filter(|t| *t != anchor.anchor && anchor.reaches(*t));
    near.filter_map(|t| Ladder::new(c, g, t).ok().map(|l| (t, l))).collect()
}

fn old_via(all: &[(Address, Ladder)], anchor: &Ladder, t: Address) -> Via {
    if anchor.reaches(t) {
        return Via::Direct;
    }
    let near = all.iter().filter_map(|(l, lad)| lad.hops(t).map(|h| (h, *l))).min();
    near.map_or(Via::Island, |(_, l)| Via::Liquid(l))
}

fn old_to_anchor(c: &Ctx, all: &[(Address, Ladder)], (g, r, anchor): (&Graph, &Rates, &Ladder), (t, amount): (Address, U256), worst: bool) -> Option<(U256, Via)> {
    if anchor.reaches(t) {
        return anchor.to_anchor(c, g, r, (t, amount), worst).map(|v| (v, Via::Direct));
    }
    let best = all.iter().filter_map(|(_, lad)| lad.hops(t)).min()?;
    let mut got: Option<(U256, Address)> = None;
    for (l, lad) in all.iter().filter(|(_, lad)| lad.hops(t) == Some(best)) {
        let Some(mid) = lad.to_anchor(c, g, r, (t, amount), worst) else { continue };
        let Some(out) = anchor.to_anchor(c, g, r, (*l, mid), worst) else { continue };
        if got.is_none_or(|(x, _)| out < x) {
            got = Some((out, *l));
        }
    }
    got.map(|(v, l)| (v, Via::Liquid(l)))
}

#[tokio::test]
async fn ladders_on_demand_give_the_same_answers() {
    let s = scene(false).await;
    set(&s.p, "dex.native_wrapped", json!(format!("{WETH:#x}"))).await;
    remember_hubs("eth_dex", &[USDC, DAI]);
    let coins: BTreeSet<Address> = s.u.reg.snapshot().iter().flat_map(|e| [e.coin, e.usdt]).collect();
    for hops in [1, 2] {
        set(&s.p, "dex.route_max_hops", json!(hops)).await;
        let g = graph::build(&s.c, &s.u.reg, &s.t, 6).expect("граф записи");
        let (rates, anchor) = (Rates::new_split(&g, &s.u.reg), Ladder::new(&s.c, &g, USDT).unwrap());
        let env = (&g, &rates, &anchor);
        let (old, new) = (old_ladders(&s.c, &g, &anchor), Liquid::new(&s.c, &anchor));
        let (mut through, mut priced) = (BTreeSet::new(), 0);
        for &t in &coins {
            let way = old_via(&old, &anchor, t);
            assert_eq!(new.via(&s.c, &g, &anchor, t), way, "{hops}: {t:#x}");
            // Прямой путь 696 не менял — его считает одна и та же лестница; сверяются монеты без него.
            let Via::Liquid(l) = way else { continue };
            through.insert(l);
            let one = U256::from(10u64).pow(U256::from(18));
            for worst in [true, false] {
                let want = old_to_anchor(&s.c, &old, env, (t, one), worst);
                priced += usize::from(want.is_some());
                assert_eq!(new.to_anchor(&s.c, env, (t, one), worst), want, "{hops}, {worst}: {t:#x}");
            }
        }
        // На одном ребре сцена не пустая: монеты идут не через одну ликвидную.
        assert!(hops == 2 || (through.len() > 1 && priced > 100), "{hops}: через {through:?}, с ценой {priced}");
    }
}
