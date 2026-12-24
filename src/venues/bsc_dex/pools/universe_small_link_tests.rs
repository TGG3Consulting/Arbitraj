//! Файл: venues/bsc_dex/pools/universe_small_link_tests.rs
//! Что делает: решение 620 (К27) — два мелких пула одной монеты в одном куске (в том числе в разных парах) — «другие» друг для
//! друга; один, а также цепочка, где второй снят сам, — спят. Пулы — запись Umbrae (universe_small_tests.rs).
//! Кто вызывает: cargo test. Моков нет.

use super::tests::{USDC, WETH, addr, umbrae};
use super::*;

#[test]
fn two_small_pools_of_a_coin_link_each_other() {
    // Монета 0x0b3e… записи: пулы с WETH и с USDC.
    let coin = addr("0x0b3e328455c4059eeb9e3f84b5543f74e24e7e1b");
    let mine: Vec<_> = umbrae().into_iter().filter(|(p, _)| p.token0 == coin).map(|(p, _)| (p, Decimal::ONE)).collect();
    let weth = mine.iter().position(|x| x.0.token1 == addr(WETH)).unwrap();
    let usdc = mine.iter().position(|x| x.0.token1 == addr(USDC)).unwrap();
    let hubs = HashSet::from([addr(WETH), addr(USDC)]);
    let run = |at: &[usize], linked: &HashSet<Address>| {
        let mut out = Vec::new();
        (joined(linked, at.iter().map(|i| mine[*i].clone()).collect(), &mut out).len(), out.len())
    };
    assert_eq!(run(&[weth, usdc], &hubs), (2, 0), "вдвоём дают круг");
    assert_eq!(run(&[weth], &hubs), (0, 1), "один — нет");
    // Без USDC среди связанных второй пул снимается, а за ним и первый.
    assert_eq!(run(&[weth, usdc], &HashSet::from([addr(WETH)])), (0, 2));
}
