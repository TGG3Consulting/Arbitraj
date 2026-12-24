//! Файл: tests/tax_extra_queue_639.rs
//! Что делает: очередь второго цикла налогов вселенной (check/tax_extra.rs; решения 639, 641), узел держит ответ на время блока:
//! - идущая проверка не обрывается, монеты, пришедшие во время неё, идут следующими вместе;
//! - монета ждёт недочитанный пул: пул дочитан и пришёл «пул готов» — проверка сразу, а не через tax.retry_s (3600 с).
//!
//! Условное: монеты — без пулов. Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, tax_extra_common}, arb::venues::bsc_dex::{check, pools}.

mod route_common;
mod tax_extra_common;

use std::collections::HashSet;
use std::time::Duration;

use alloy_primitives::Address;
use tokio::sync::mpsc;

use arb::core::types::PoolRef;
use arb::venues::bsc_dex::check::recheck::Queue;
use arb::venues::bsc_dex::check::tax_extra::Extra;
use arb::venues::bsc_dex::pools::discover::Found;
use route_common::{USDT, base};
use tax_extra_common::{head, held, until};

#[tokio::test]
async fn additions_during_a_check_go_next_together() {
    let (p, go) = held(&[]).await;
    p.tokens.set(&[arb::core::types::Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) }]);
    let (tx, _events) = mpsc::channel(64);
    let (pools, pass, mut extra) = (p.pools(tx), Queue::default(), Extra::default());
    head(&pools.heads);
    let coin = |i: u8| Address::repeat_byte(i);
    extra.add(&pools, &pass, [coin(1), USDT]);
    tokio::time::sleep(Duration::from_millis(300)).await; // проверка первой монеты стоит на узле
    extra.add(&pools, &pass, [coin(2)]);
    extra.add(&pools, &pass, [coin(3), coin(2)]);
    assert!(pass.take().0.is_empty(), "сцена: проверка уже кончилась");
    go.send(true).unwrap();
    let next = async || {
        loop {
            let got = pass.take().0;
            if !got.is_empty() {
                return got;
            }
            pass.notified().await;
        }
    };
    let wait = Duration::from_secs(10);
    let first = tokio::time::timeout(wait, next()).await.expect("идущую проверку оборвали");
    assert_eq!(first, HashSet::from([coin(1)]), "расчётная монета не проверяется");
    let second = tokio::time::timeout(wait, next()).await.expect("новые монеты потеряны");
    assert_eq!(second, HashSet::from([coin(2), coin(3)]));
}

#[tokio::test]
async fn an_addition_waiting_for_its_pool_wakes_by_the_ready_signal() {
    let (p, go) = held(&[]).await;
    go.send(true).unwrap();
    p.tokens.set(&[arb::core::types::Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) }]);
    let (tx, _events) = mpsc::channel(64);
    let (pools, pass, mut extra) = (p.pools(tx), Queue::default(), Extra::default());
    head(&pools.heads);
    let (coin, pool) = (Address::repeat_byte(1), PoolRef::Contract(Address::repeat_byte(2)));
    pools.loading.add(&[Found {
        family: base("pancakeswap_v2", Some(2500), Address::repeat_byte(2), coin, USDT).family,
        reference: pool.clone(),
        token0: coin,
        token1: USDT,
        coin,
        fee_pips: None,
        tick_spacing: None,
        bin_step: None,
        key: None,
        hooks: None,
    }]);
    extra.add(&pools, &pass, [coin]);
    let why = || pools.checks.coin(&coin).and_then(|c| c.wait).unwrap_or_default();
    assert!(until(|| why().contains("ещё загружаются")).await, "{}", why());
    tokio::time::sleep(Duration::from_millis(100)).await; // цикл встал ждать
    pools.signals.pool_ready();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(why().contains("ещё загружаются"), "пул ещё не дочитан: {}", why());
    pools.loading.done(&pool);
    pools.signals.pool_ready();
    assert!(until(|| !why().contains("ещё загружаются")).await, "монета ждёт tax.retry_s");
}
