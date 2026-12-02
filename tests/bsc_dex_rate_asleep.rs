//! Файл: tests/bsc_dex_rate_asleep.rs
//! Что делает: решение арбитра 29.11.2026 (ветка claude/settle-base-feed) — перевод сумм по пулам «X — расчётная
//! монета» (quote/rate.rs best_in и всё, что через него: rate::to_usdt / from_usdt, газ пути, глубина в USD, налоги,
//! проба, лесенка) НЕ берёт спящие (мелкие) пулы — их обмены не слушаются (pools/depth.rs), состояние устарело. На
//! РЕАЛЬНОЙ записи routes_2026-10-29 (tests/route_common): пулы CAKE — USDT PancakeSwap V3 и Uniswap V3 с прочитанными
//! словами тиков. Проверяется: (1) оба бодрствуют — итог = максимум из двух пулов по отдельности; (2) лучший спит —
//! итог = выход второго, тот же через rate::to_usdt реестра; (3) оба спят — честный отказ NoRoute с причиной (спящий
//! пул назван), а не молчаливое «нет курса»; (4) проснулся — снова прежний итог.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::quote::rate, pools::registry, tests/route_common.

mod route_common;

use alloy_primitives::U256;

use arb::core::types::PoolRef;
use arb::gateway::errors::ErrorCode;
use arb::venues::bsc_dex::quote::rate;

use route_common::{CAKE, CAKE_USDT_PCS, CAKE_USDT_UNI, USDT};

#[tokio::test]
async fn asleep_rate_pools_excluded_with_reason() {
    let p = route_common::parts().await;
    let (ctx, reg) = (&p.ctx, &p.registry);
    // 1 CAKE (18 знаков записи) — сумма, которую оба пула записи принимают целиком.
    let amount = U256::from(10u64).pow(U256::from(18u8));
    let pcs = reg
        .entry(&PoolRef::Contract(CAKE_USDT_PCS))
        .expect("пул PCS записи");
    let uni = reg
        .entry(&PoolRef::Contract(CAKE_USDT_UNI))
        .expect("пул Uni записи");
    let one = |e: &std::sync::Arc<arb::venues::bsc_dex::pools::registry::Entry>| {
        rate::best_in(ctx, std::slice::from_ref(e), CAKE, CAKE, amount)
            .expect("пул записи считает сумму")
    };
    let (a, b) = (one(&pcs), one(&uni));

    // (1) Оба бодрствуют — максимум.
    let both = rate::best_in(ctx, &reg.pair_arcs(CAKE, USDT), CAKE, CAKE, amount).unwrap();
    assert_eq!(both, a.max(b));
    assert_eq!(rate::to_usdt(ctx, reg, USDT, CAKE, amount).unwrap(), both);

    // The most recently received pool must not renew an older winning quote.
    assert_ne!(a, b);
    let now = chrono::Utc::now();
    let old = now - chrono::Duration::seconds(12);
    let (winner, other) = if a > b {
        (CAKE_USDT_PCS, CAKE_USDT_UNI)
    } else {
        (CAKE_USDT_UNI, CAKE_USDT_PCS)
    };
    reg.update(&PoolRef::Contract(winner), |e| e.pool.received_at = old);
    reg.update(&PoolRef::Contract(other), |e| e.pool.received_at = now);
    assert_eq!(
        rate::to_usdt_observed(ctx, reg, USDT, CAKE, amount).unwrap(),
        (both, Some(old)),
    );

    // (2) Лучший спит — итог второго (и через реестр).
    let (best_ref, other) = if a >= b {
        (CAKE_USDT_PCS, b)
    } else {
        (CAKE_USDT_UNI, a)
    };
    reg.update(&PoolRef::Contract(best_ref), |e| e.asleep = true);
    assert_eq!(
        rate::best_in(ctx, &reg.pair_arcs(CAKE, USDT), CAKE, CAKE, amount).unwrap(),
        other
    );
    assert_eq!(rate::to_usdt(ctx, reg, USDT, CAKE, amount).unwrap(), other);

    // (3) Оба спят — отказ с причиной.
    let second = if best_ref == CAKE_USDT_PCS {
        CAKE_USDT_UNI
    } else {
        CAKE_USDT_PCS
    };
    reg.update(&PoolRef::Contract(second), |e| e.asleep = true);
    let err = rate::to_usdt(ctx, reg, USDT, CAKE, amount).unwrap_err();
    assert_eq!(err.code, ErrorCode::NoRoute);
    assert!(
        err.message.contains("неспящего"),
        "причина названа: {}",
        err.message
    );

    // (4) Проснулись — прежний итог.
    for r in [CAKE_USDT_PCS, CAKE_USDT_UNI] {
        reg.update(&PoolRef::Contract(r), |e| e.asleep = false);
    }
    assert_eq!(rate::to_usdt(ctx, reg, USDT, CAKE, amount).unwrap(), both);
}
