//! Файл: tests/cycle_fresh_692.rs
//! Что проверяет: решение 692 — круг DEX ↔ DEX через пул рынка доходит до сделки. Перед сделкой пулы перечитываются, и свежая
//! запись вне реестра (поколение 0) в книге глубины рынка не посчитана никогда: допуск отказывал каждому такому кругу
//! «глубина рыночного пула ещё не посчитана на этом состоянии» (бот Ethereum 26.12.2026, круг UNI, 22:02–22:13 UTC).
//! - свежая запись пула рынка: глубина считается, вердикт — по её резервам;
//! - книга рынка от этого не меняется;
//! - запись реестра рынка, чью глубину рынок ещё не посчитал, — прежний отказ (граф ждёт рынок).
//!
//! Данные: пары Uniswap V2 Ethereum (tests/data/universe_rate_640). Условное: у обмелевшей записи резервы в 100 000 раз меньше.
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_rate_common}.

mod route_common;
mod universe_rate_common;

use alloy_primitives::U256;

use arb::core::types::PoolState;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::select::{Need, deep_side};
use universe_rate_common::{WETH_USDT, market_depth, pairs, place};

#[tokio::test]
async fn fresh_state_of_a_market_pool_passes_the_gate() {
    let s = place(false).await;
    pairs(&s.c).into_iter().for_each(|e| s.p.registry.put(e));
    assert!(s.u.reg.is_peer(&WETH_USDT), "сцена: пул — рынка, у вселенной его нет");
    let known = s.u.reg.get(&WETH_USDT).unwrap();
    let gate = |e: &Entry| deep_side(&s.p.ctx, &s.u.reg, &s.p.tokens, e, 6, Need::Both);
    let why = gate(&known).expect_err("рынок глубину ещё не считал");
    assert!(why.contains("ещё не посчитана"), "{why}");
    market_depth(&s);
    assert_eq!(gate(&known), Ok(None));
    let before = s.p.registry.depth().last(&WETH_USDT).unwrap();

    // Перечтение перед сделкой: load.rs renewed ставит поколение 0.
    let mut fresh = known.clone();
    fresh.state_gen = 0;
    assert_eq!(gate(&fresh), Ok(None), "свежая запись пула рынка не допущена");
    if let PoolState::V2 { reserve0, reserve1 } = &mut fresh.pool.state {
        (*reserve0, *reserve1) = (*reserve0 / U256::from(100_000), *reserve1 / U256::from(100_000));
    }
    assert!(gate(&fresh).unwrap().is_some(), "обмелевший пул принят по старой глубине");

    let after = s.p.registry.depth().last(&WETH_USDT).unwrap();
    assert_eq!((before.band.buy, before.band.sell), (after.band.buy, after.band.sell), "книга рынка изменена");
    assert_eq!(gate(&known), Ok(None));
}
