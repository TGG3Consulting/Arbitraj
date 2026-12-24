//! Файл: tests/universe_attach_638.rs
//! Что делает: решение 638 — подключение пулов вселенной (настоящий pools/universe_attach.rs attach на записи 46 пар
//! Uniswap V2 Ethereum, блок 26700405 — tests/universe_attach_common) не ломает якорь, и проход кругов идёт по вселенной:
//! - якорь дозасеян до сеанса (как pools/universe.rs run): после подключения всех пар USDT остаётся «USDT», фоновый граф
//!   вселенной построен, вселенная готова, отбор нашёл оба круга USDT, проход перебрал рёбра графа вселенной;
//! - якоря в списке нет, USDT безымянный (до 638 — состояние живого бота): граф и готовность берут закреплённый контракт;
//! - ответы symbol(): безымянный получает имя, известный «USDT» остаётся.
//!
//! До 638 первый случай падал на «готова»: attach затирал тикер USDT адресом. Прежний тест 635 дозасевал якорь сам и
//! пулы клал мимо attach, поэтому дефекта не видел.
//! Круги этой записи в убыток (99,26 и 98,93 USDT со 100 — tests/nocex_579_t6_record.rs), поэтому проход их отсекает
//! границей: сигналов и кругов в памяти нет, это верно. Условное: газ прохода.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, universe_attach_common}, arb::venues::bsc_dex::{parts, universe_link, pools, quote}.

mod route_common;
mod universe_attach_common;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use alloy_primitives::{Address, U256, address};

use arb::core::types::PoolRef;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::parts_universe::Universe;
use arb::venues::bsc_dex::pools::{universe_enum, universe_meta, universe_select};
use arb::venues::bsc_dex::quote::{cycle_scan_uni, cycle_tally};
use arb::venues::bsc_dex::universe_link::live;
use arb::venues::bsc_dex::universe_ready::why_not;
use universe_attach_common::{CIRCLE, place, session};

const USDT: Address = address!("0xdac17f958d2ee523a2206206994597c13d831ec7");
const WETH: Address = address!("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2");
const USDC: Address = address!("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48");
/// Цена газа прохода, wei (условная).
const GAS: u64 = 1_000_000_000;

/// Вселенная готова, её отбор видит оба круга записи, проход перебирает её граф. Ошибок нет (паника теста).
async fn goes_by_universe(p: &Parts, u: &Universe) {
    let want: HashSet<PoolRef> = CIRCLE.map(PoolRef::Contract).into();
    let q = p.quoting_of(u, false);
    let mut seen = None;
    for _ in 0..500 {
        if live(&p.ctx, u) {
            seen = universe_select::pick(&q).await.ok();
            if seen.as_ref().is_some_and(|s| s.0 == want) {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(why_not(&p.ctx, u), None, "вселенная не готова");
    assert_eq!(seen, Some((want, HashSet::from([USDT, WETH, USDC]))), "отбор кругов");
    let got = cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной");
    assert!(got.is_empty() && u.scan.lock().await.kept.is_empty(), "круги записи в убыток");
    let n = cycle_tally::last("eth_dex")[0].1["enum"]["starts"].as_u64().unwrap();
    assert!(n >= 3, "проход перебрал рёбер вселенной: {n}");
}

#[tokio::test]
async fn attached_pools_keep_the_anchor_and_the_pass_goes_by_universe() {
    let p = place().await;
    let (u, _events) = session(&p, true).await;
    assert_eq!(u.tokens.ticker_of(USDT).as_deref(), Some("USDT"), "подключение переименовало USDT");
    assert_eq!(u.tokens.usdt(&p.ctx).unwrap(), USDT);
    assert_eq!(u.tokens.ticker_of(WETH), Some(format!("{WETH:#x}")), "новый токен — под своим адресом");
    goes_by_universe(&p, &u).await;
}

#[tokio::test]
async fn graph_and_readiness_take_the_pinned_anchor() {
    let p = place().await;
    let (u, _events) = session(&p, false).await;
    assert_eq!(u.tokens.ticker_of(USDT), Some(format!("{USDT:#x}")));
    assert!(u.tokens.usdt(&p.ctx).is_err(), "сцена: по тикеру якоря нет");
    goes_by_universe(&p, &u).await;
}

#[tokio::test]
async fn symbols_name_only_the_nameless() {
    let p = place().await;
    let (u, _events) = session(&p, true).await;
    let mc = p.ctx.addr("dex.multicall3").unwrap();
    let list = [USDT, WETH, USDC];
    // Список безымянных собран раньше ответа: пока ждали узел, имя USDT уже дал дозасев.
    let got = universe_enum::aggregate(&p.ctx, mc, &universe_meta::calls(&[], &list)).await.unwrap();
    assert!(got.iter().all(Result::is_ok), "ответы symbol() — из записи");
    universe_meta::take(&p.ctx, &u.tokens, (&[], &list), &got);
    let names: HashMap<Address, String> = u.tokens.all().into_iter().map(|t| (t.address, t.ticker)).collect();
    assert_eq!(list.map(|t| names[&t].as_str()), ["USDT", "WETH", "USDC"]);
}
