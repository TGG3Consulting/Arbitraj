//! Файл: tests/dexdex_closed_circle_667.rs
//! Что проверяет: решение 667 — круг DEX ↔ DEX на Ethereum, когда строителям его отдать нельзя (closed/cycle.rs check):
//! - включённые строители есть, но все закрыты для кругов защитой (channel.off_for_cycles) — круг не уходит ни строителям, ни
//!   открытым каналом; событие владельцу — одно на смену; покупка уходит всем строителям;
//! - решение 670: не включён ни один строитель или у включённых нет адреса — тоже отказ, а не открытый канал;
//! - сеть не Ethereum — прежний канал, даже если отметки защиты остались.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::venues::bsc_dex::closed. Настройки: числа сцены.
//! Память «уже сказано» — на процесс и площадку, поэтому сцены Ethereum идут одним тестом.

mod private_buy_common;

use std::time::Duration;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Side, TradeRequest};
use arb::gateway::core_out_must::MustOut;
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::builders::ALL;
use arb::venues::bsc_dex::closed::cycle;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::txs::{Done, Env};
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use private_buy_common::{BSC, builders_on, channel_on, coin, posts, posts_until, scene, set, swap};

async fn circle(env: &Env, nonces: &Nonces) -> GatewayResult<Done> {
    let req = TradeRequest {
        venue: env.ctx.venue(), asset: coin(0x77), side: Side::Sell, qty: Decimal::ONE, worst_price: arb::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: "круг667".into(), route: None, exit_position: false, remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    };
    let slot = nonces.acquire(&env.ctx).await?;
    let call = (Address::repeat_byte(0x42), vec![0xc1, 0xc1].into(), U256::ZERO);
    let run = cycle::send(env, &slot, call, None, (None, None), &req);
    tokio::time::timeout(Duration::from_secs(20), run).await.expect("итог круга не пришёл")
}

/// Настройка `name` у всех строителей.
async fn all(c: &Ctx, name: &str, v: bool) {
    for b in &ALL {
        set(c, name, Scope::Channel(b.id.into()), json!(v)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn circles_wait_while_every_builder_is_closed_to_them() {
    let (w, env, nonces) = builders_on("circle667-shut").await;
    let (tx, mut out) = tokio::sync::mpsc::channel(64);
    env.stats.set_out(MustOut::new(tx, &env.ctx.settings, &env.ctx.journal));
    let mut said = async || {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut n = 0;
        while let Ok(ev) = out.try_recv() {
            n += usize::from(matches!(ev, MarketEvent::Notice { text, .. } if text.contains("Круги DEX ↔ DEX стоят")));
        }
        n
    };
    let refused = async || {
        let e = circle(&env, &nonces).await.err().expect("круг ушёл");
        assert_eq!(e.code, ErrorCode::NotConfigured, "{}", e.message);
        assert!(e.message.contains("channel.off_for_cycles"), "{}", e.message);
    };
    all(&env.ctx, "channel.off_for_cycles", true).await;
    refused().await;
    refused().await;
    assert_eq!((posts(&w, 0).await.len(), said().await), (0, 1), "отправок нет, событие одно");

    // Покупок не касается: уходит всем пяти строителям и никуда больше.
    swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    let sent = posts(&w, 5).await;
    assert!(ALL.iter().all(|b| sent.contains_key(b.id)));

    // Одного вернули — круг уходит ему одному; снова закрыли — отказ и новое событие.
    set(&env.ctx, "channel.off_for_cycles", Scope::Channel("eth_titan".into()), json!(false)).await;
    circle(&env, &nonces).await.unwrap_or_else(|e| panic!("{}", e.message));
    let sent = posts_until(&w, 6).await;
    assert_eq!((sent.len(), sent[5].0.as_str()), (6, "eth_titan"));
    all(&env.ctx, "channel.off_for_cycles", true).await;
    refused().await;
    assert_eq!(said().await, 1);

    // Включённых строителей нет вовсе (решение 670) — тоже отказ; круги и так стояли, второй раз об этом не говорится.
    all(&env.ctx, "channel.enabled", false).await;
    let e = circle(&env, &nonces).await.err().expect("круг ушёл");
    assert!(e.code == ErrorCode::NotConfigured && e.message.contains("включить строителя"), "{}", e.message);
    assert_eq!((posts_until(&w, 6).await.len(), said().await), (6, 0));
    // Включены снова, но без адреса — готового нет: прежде такой круг ушёл бы открытым каналом.
    all(&env.ctx, "channel.off_for_cycles", false).await;
    all(&env.ctx, "channel.enabled", true).await;
    circle(&env, &nonces).await.unwrap_or_else(|e| panic!("{}", e.message));
    for b in &ALL {
        env.ctx.settings.set("channel.url", Scope::Channel(b.id.into()), None, "тест").await.unwrap();
    }
    let e = circle(&env, &nonces).await.err().expect("круг ушёл");
    assert_eq!(e.code, ErrorCode::NotConfigured, "{}", e.message);
    let sent = posts_until(&w, 11).await;
    assert!(sent.len() == 11 && sent.iter().all(|(id, _)| id != "ethereum_public"));
    assert_eq!(said().await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_networks_keep_the_open_channel() {
    let (w, url, env, nonces) = scene(BSC, "circle667-bsc").await;
    channel_on(&env.ctx, &url, "blockrazor", "single", None).await;
    all(&env.ctx, "channel.enabled", true).await;
    all(&env.ctx, "channel.off_for_cycles", true).await;
    circle(&env, &nonces).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(posts(&w, 1).await.keys().collect::<Vec<_>>(), ["blockrazor"]);
}
