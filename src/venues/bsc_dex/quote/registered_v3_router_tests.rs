//! Файл: venues/bsc_dex/quote/registered_v3_router_tests.rs
//! Что делает: Т1 (И6) — прямой роутер Treble Spot перед ордером: у кошелька с исполнителем к узлу не идёт ни одного
//! запроса (пул исполняется шагом исполнителя, как до Т1); без исполнителя роутер сверяется; пара с расчётной монетой не
//! из dex.router_exact_tokens (USDC) роутер не зовёт никогда.
//! Кто вызывает: cargo test. От чего зависит: replay_node.rs, config/first_run_dex.json. Настройки: нет.

use alloy_primitives::{Address, B256, U64, U256, address};

use super::super::super::pools::{families, registry::Entry};
use super::super::super::replay_node;
use super::super::white_state::Head;
use super::own_router;
use crate::core::types::{Pool, PoolRef, PoolState, VenueId};

const WETH: Address = address!("4200000000000000000000000000000000000006");
const DEGEN: Address = address!("4ed4e862860bed51a9570b96d89af5e1b0efefed");
const USDC: Address = address!("833589fcd6edb6e08f4c7c32d4f71b54bda02913");

#[tokio::test]
async fn treble_router_is_read_only_without_an_executor() {
    let n = replay_node::start("treble-router", (8453, "base_dex", "base"), Vec::new(), &[]).await;
    replay_node::profile(&n, "treble-spot").await;
    let ctx = &n.parts.ctx;
    let f = families::make("treble-spot", "algebra_integral_treble_spot").unwrap();
    let mut e = Entry {
        family: f,
        pool: Pool {
            venue: VenueId("base_dex".into()),
            family: f.id.into(),
            kind: f.kind,
            reference: PoolRef::Contract(Address::repeat_byte(5)),
            token0: WETH,
            token1: DEGEN,
            fee_pips: None,
            tick_spacing: None,
            bin_step: None,
            hooks: None,
            state: PoolState::Algebra {
                sqrt_price_x96: U256::ZERO,
                tick: 0,
                liquidity: 0,
                fee: 710,
                fee_otz: None,
            },
            block: 1,
            received_at: chrono::Utc::now(),
        },
        ticker: "DEGEN".into(),
        coin: DEGEN,
        usdt: WETH,
        key: None,
        ticks: None,
        bins: None,
        synced_block: 1,
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    };
    let head = Head {
        hash: B256::repeat_byte(1),
        number: U64::from(1u8),
        timestamp: U64::from(1u8),
    };
    let executor = Some(Address::repeat_byte(7));
    n.take();
    assert_eq!(
        own_router(ctx, &e, (WETH, DEGEN), Some(head), executor).await,
        None
    );
    assert_eq!(n.take(), (0, 0, 0), "с исполнителем — ни запроса, ни шага");
    assert_eq!(
        own_router(ctx, &e, (WETH, DEGEN), Some(head), None).await,
        None,
        "пустая запись — роутер не сверен"
    );
    assert!(n.take().2 > 0, "без исполнителя роутер сверяется");
    (e.pool.token0, e.pool.token1) = (WETH, USDC);
    assert_eq!(
        own_router(ctx, &e, (USDC, WETH), Some(head), None).await,
        None
    );
    assert_eq!(n.take(), (0, 0, 0), "USDC не в dex.router_exact_tokens");
}
