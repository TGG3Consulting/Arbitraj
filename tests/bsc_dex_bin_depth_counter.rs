//! Файл: tests/bsc_dex_bin_depth_counter.rs
//! Что делает: аудит pools g–o, п. 3 — порог глубины полосы бинов dex.bin_depth_usd во встречном токене записи
//! (pools/bin_depth.rs) на РЕАЛЬНОЙ записи routes_2026-10-29 (блок 130521896; пул WBNB — USDT V2 0x16b9…0dae с
//! записанными резервами — tests/route_common): (1) встречный — расчётная монета (USDT) — порог 1 в 1, как раньше;
//! (2) встречный WBNB — порог = выход WBNB на точный вход порога в USDT в пул «WBNB — USDT» (rate::from_usdt — тот же
//! механизм, что лесенка ladder_counter.rs), в единицах WBNB (decimals 18 записи); то же у known (без сети);
//! (3) встречный без пула «X — USDT» (BTCB записи) — NoRoute / Some(Err) с причиной; (4) пул курса спит — курса нет;
//! (5) dex.bin_depth_usd не задана — limit: ошибка, known: None (проверка после события не применяется, как раньше).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::pools::bin_depth, quote::rate, tests/route_common.

mod route_common;

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::PoolRef;
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::num;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::bin_depth;
use arb::venues::bsc_dex::quote::rate;

use route_common::{BTCB, USDT, WBNB, WBNB_USDT_V2};

async fn depth(p: &Parts, v: Option<serde_json::Value>) {
    p.ctx
        .settings
        .set(
            bin_depth::SETTING,
            Scope::Venue("bsc_dex".into()),
            v,
            "тест",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn bin_depth_limit_in_counter_token() {
    let p = route_common::parts().await;
    let (ctx, tokens, reg) = (&p.ctx, &p.tokens, &p.registry);

    // (5) Не задана — загрузчик: ошибка; проверка после события: не применяется.
    depth(&p, None).await;
    assert!(bin_depth::limit(ctx, tokens, reg, USDT).await.is_err());
    assert!(bin_depth::known(ctx, tokens, reg, USDT).is_none());

    depth(&p, Some(json!(100))).await;
    // (1) Встречный — расчётная монета: 1 в 1.
    let usd = Decimal::from(100u32);
    assert_eq!(bin_depth::limit(ctx, tokens, reg, USDT).await.unwrap(), usd);
    assert_eq!(bin_depth::known(ctx, tokens, reg, USDT), Some(Ok(usd)));

    // (2) WBNB — по курсу пула записи «WBNB — USDT».
    let e18 = U256::from(100u64) * U256::from(10u64).pow(U256::from(18u8));
    let raw = rate::from_usdt(ctx, reg, USDT, WBNB, e18).unwrap();
    let want = num::to_decimal(raw, 18).unwrap();
    assert!(
        want > Decimal::ZERO && want < usd,
        "100 USDT — меньше 100 WBNB: {want}"
    );
    assert_eq!(
        bin_depth::limit(ctx, tokens, reg, WBNB).await.unwrap(),
        want
    );
    assert_eq!(bin_depth::known(ctx, tokens, reg, WBNB), Some(Ok(want)));

    // (3) Нет пула «BTCB — USDT» — курса нет, причина.
    assert!(reg.by_pair(BTCB, USDT).is_empty());
    let e = bin_depth::limit(ctx, tokens, reg, BTCB).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::NoRoute);
    assert!(
        matches!(bin_depth::known(ctx, tokens, reg, BTCB), Some(Err(w)) if w.contains("нет курса"))
    );

    // (4) Пул курса спит — курса нет.
    reg.update(&PoolRef::Contract(WBNB_USDT_V2), |e| e.asleep = true);
    assert!(bin_depth::limit(ctx, tokens, reg, WBNB).await.is_err());
    assert!(matches!(
        bin_depth::known(ctx, tokens, reg, WBNB),
        Some(Err(_))
    ));
}
