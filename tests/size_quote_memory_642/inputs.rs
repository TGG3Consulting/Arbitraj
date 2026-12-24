//! Файл: tests/size_quote_memory_642/inputs.rs
//! Что делает: решение 642 — входы отпечатка по одному: смена каждого меняет отпечаток или находку; выключенная память
//! (часть tests/size_quote_memory_642.rs, вынесено по размеру).
//! Кто вызывает: tests/size_quote_memory_642.rs.
//! От чего зависит: scene.rs, tests/route_common.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::U256;
use serde_json::json;

use arb::core::types::{CheckState, CoinCheck, CostKind, PoolRef, Side, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::quote::route_cache;
use arb::venues::bsc_dex::quote::routing::{self, Input};
use arb::venues::bsc_dex::quote::size_memory::{self, stamp::Stamp};

use crate::route_common::{
    self, BTCB, BTCB_WBNB_PCS, CAKE, CAKE_WBNB_PCS, USDT, WBNB, WBNB_USDT_V2,
};
use crate::scene::{CALM, Turn, cake, input, point, scene, set, share, taxes, warm};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_input_changes_the_stamp() {
    let (p, _turn) = scene("graph", "on").await;
    let take = || Stamp::take(&p.quoting(), CAKE).expect("отпечаток собирается");
    let venue = || Scope::Venue("bsc_dex".into());
    let channel = || Scope::Channel("club48".into());
    let mut last = take();
    assert!(last == take(), "без смены входов отпечаток тот же");
    let mut moved = |what: &str| {
        let now = take();
        assert!(last != now, "{what}: отпечаток должен смениться");
        last = now;
    };
    p.heads.observe(130_521_897);
    moved("блок");
    let other = route_common::parts_from("tests/data/routes_2026-10-30").await;
    for pool in [CAKE_WBNB_PCS, WBNB_USDT_V2] {
        p.registry
            .put(other.registry.get(&PoolRef::Contract(pool)).unwrap());
        moved("событие пула");
    }
    let far = PoolRef::Contract(BTCB_WBNB_PCS);
    p.checks.update_pool(&far, |f| f.gas_sell = Some(130_000));
    moved("газ обмена пула");
    p.checks
        .update_pool(&far, |f| f.quoter.sell = Some(Err("не сошлось".into())));
    moved("сверка с квотером");
    p.checks.set_coin(CoinCheck {
        venue: VenueId("bsc_dex".into()),
        asset: cake(),
        taxes: CheckState::Known(taxes(1)),
        source: "тест".into(),
        checked_at: None,
        wait: None,
    });
    moved("налоги монеты");
    p.ctx.index.ban(&far, "тест");
    moved("запрет пула");
    assert!(p.ctx.index.unban(&far));
    moved("запрет снят");
    p.ctx.index.ban(&far, "тест");
    assert!(p.ctx.index.unban(&far));
    moved("запрет поставлен и снят");
    // Кошелёк поколения настроек не меняет: исполнитель виден только по записи кошелька.
    let settings = p.ctx.settings.generation();
    route_common::executor(&p, "0x1111111111111111111111111111111111111111").await;
    assert_eq!(
        settings,
        p.ctx.settings.generation(),
        "кошелёк — не настройка"
    );
    moved("исполнитель кошелька");
    set(&p, channel(), "channel.tip_enabled", json!(true)).await;
    moved("чаевые канала");
    set(&p, channel(), "channel.enabled", json!(false)).await;
    moved("канал отправки");
    set(&p, venue(), "dex.route_paths_ttl_ms", json!(60_000)).await;
    moved("настройка");
    let allowed = HashSet::from([WBNB, BTCB]);
    let s = route_cache::Search {
        usdt: USDT,
        coin: CAKE,
        allowed: &allowed,
        max_hops: 3,
        max_paths: 50,
        cap: None,
    };
    route_cache::paths(&p.ctx, &p.registry, &p.tokens, 18, &s).unwrap();
    moved("набор путей");
    p.mids
        .set(p.mids.active(&p.ctx).into_iter().take(1).collect());
    moved("промежуточные");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn call_inputs_are_part_of_the_key() {
    let (p, _turn) = scene("classic", "on").await;
    let q = p.quoting();
    warm(&q, Side::Sell, "100").await;
    let gas: &dyn Fn(&mut Input) = &|i| i.gas = U256::from(2_000_000_000u64);
    let tax: &dyn Fn(&mut Input) = &|i| i.taxes = taxes(1);
    for (what, call) in [("цена газа", gas), ("налоги вызова", tax)] {
        let got = point(&q, Side::Sell, "100", &share(), &Turn { call, ..CALM }).await;
        assert!(!got.1, "{what}: прежний ответ не годится");
    }
    // Объём — точный: другая запись того же числа считается заново.
    warm(&q, Side::Sell, "100").await;
    assert!(
        !point(&q, Side::Sell, "100.0", &share(), &CALM).await.1,
        "100 и 100.0 — разные ключи"
    );
    // Разрешения и чаевые в запоминаемую часть не входят: их добавляет finish после неё.
    let raw = routing::run(q.clone(), input(&q, Side::Sell, "100"))
        .await
        .unwrap();
    assert!(
        !raw.costs
            .iter()
            .any(|c| matches!(c.kind, CostKind::ApproveGas | CostKind::ChannelTip))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_and_unset_never_enter() {
    let (p, _turn) = scene("classic", "off").await;
    let q = p.quoting();
    for unset in [false, true] {
        if unset {
            let v = Scope::Venue("bsc_dex".into());
            p.ctx
                .settings
                .set(size_memory::SETTING, v, None, "тест")
                .await
                .unwrap();
        }
        let before = Arc::new(Stamp::take(&q, CAKE).unwrap());
        let memo = async {
            size_memory::enter(&q, &q, &input(&q, Side::Buy, "10"), false, false).is_some()
        };
        assert!(!size_memory::offered(before, Duration::ZERO, memo).await);
        for _ in 0..3 {
            assert!(!point(&q, Side::Buy, "10", &share(), &CALM).await.1);
        }
    }
}
