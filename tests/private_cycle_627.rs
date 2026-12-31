//! Файл: tests/private_cycle_627.rs
//! Что делает: решение 627 — круги DEX ↔ DEX на Ethereum (closed/cycle.rs). Проверяет: строители готовы — круг уходит им
//! бандлом на следующий блок с чаевыми, которые выбрал круг; не готовы — не уходит (решение 670); BSC — прежний вызов, те же байты; невход — без
//! отмены, без стопа и паузы монеты (счёт невходов круга у ядра — core/private_miss_tests.rs); после перезапуска круг монеты не называет.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::venues::bsc_dex::closed. Настройки: числа сцены.

mod private_buy_common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy::consensus::{Transaction, TxEnvelope};
use alloy::eips::eip2718::Decodable2718;
use alloy_primitives::{Address, B256, U256, hex};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Side, TradeRequest, TxOutcome};
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::{builders, cycle, stop};
use arb::venues::bsc_dex::exec::txs::{self, Done, Env};
use arb::venues::bsc_dex::wallet::closed_row;
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use arb::venues::bsc_dex::wallet::queue_store::Cancels;
use private_buy_common::{BSC, ETH, Fate, HEAD, builders_on, channel_on, coin, posts, posts_until, raw_of, scene, set, swap_of};

/// Запрос круга: сторона Sell, «база → база» (exec/cycle_steps.rs trade_request).
fn request(env: &Env) -> TradeRequest {
    TradeRequest {
        venue: env.ctx.venue(), asset: coin(0x77), side: Side::Sell, qty: Decimal::ONE, worst_price: arb::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: "круг627".into(), route: None, exit_position: false, remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

/// Отправка круга: новым вызовом или прежним (`old`).
async fn send(env: &Env, nonces: &Nonces, tip: Option<u128>, old: bool) -> GatewayResult<Done> {
    let slot = nonces.acquire(&env.ctx).await?;
    let call = (Address::repeat_byte(0x42), vec![0xc1, 0xc1].into(), U256::ZERO);
    let run = async {
        match old {
            true => txs::send_tipped(env, &slot, call, txs::Goal::Swap, None, None, (tip, None)).await,
            false => cycle::send(env, &slot, call, None, (tip.map(|t| (t, true)), None), &request(env)).await,
        }
    };
    tokio::time::timeout(Duration::from_secs(20), run).await.expect("итог круга не пришёл")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cycle_goes_to_the_builders_with_its_own_tip() {
    let (w, env, nonces) = builders_on("cycle-send").await;
    let done = send(&env, &nonces, Some(700_000_000), false).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::Included);
    let sent = posts(&w, 5).await;
    for b in &builders::ALL {
        let body = &sent[b.id];
        assert_eq!((&body["method"], &body["params"][0]["blockNumber"]), (&json!("eth_sendBundle"), &json!(format!("{:#x}", HEAD + 1))));
        let raw = hex::decode(raw_of(body)).unwrap();
        let tx = TxEnvelope::decode_2718(&mut raw.as_slice()).unwrap();
        assert_eq!(tx.max_priority_fee_per_gas(), Some(700_000_000), "{}", b.id);
    }
}

/// Сеть другая: тело отправки — то же, что у прежнего вызова. Ethereum без строителей (решение 670): ни новый вызов, ни прежний
/// не отправляют ничего.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unconfigured_cycle_keeps_its_bytes_and_ethereum_refuses() {
    async fn body(old: bool) -> serde_json::Value {
        let (w, url, env, nonces) = scene(BSC, &format!("cycle-bsc-{old}")).await;
        channel_on(&env.ctx, &url, "blockrazor", "single", Some(BSC.chain)).await;
        send(&env, &nonces, None, old).await.unwrap_or_else(|e| panic!("{}", e.message));
        posts(&w, 1).await.remove("blockrazor").unwrap()
    }
    assert_eq!(raw_of(&body(false).await), raw_of(&body(true).await));

    let (w, url, env, nonces) = scene(ETH, "cycle-eth-none").await;
    channel_on(&env.ctx, &url, "ethereum_public", "single", Some("ethereum")).await;
    for (old, code) in [(false, ErrorCode::NotConfigured), (true, ErrorCode::NotApplicable)] {
        let e = send(&env, &nonces, None, old).await.err().expect("круг ушёл");
        assert_eq!(e.code, code, "{}", e.message);
    }
    assert!(posts(&w, 0).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missed_cycle_costs_nothing_and_stops_no_coin() {
    let (w, env, nonces) = builders_on("cycle-miss").await;
    for (name, n) in [("send.private_miss_max", 1), ("send.private_miss_pause_s", 600)] {
        set(&env.ctx, name, Scope::Venue("eth_dex".into()), json!(n)).await;
    }
    *w.fate.lock().unwrap() = Fate::Missed;
    *w.extra.lock().unwrap() = "Titan (titanbuilder.xyz)".into();
    let done = send(&env, &nonces, None, false).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!((done.chain.outcome, done.chain.gas_bnb), (TxOutcome::NotIncluded, None));
    assert!(done.cancel.is_none() && done.cancels.is_empty());
    assert_eq!(posts(&w, 5).await.len(), 5);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(stop::paused(&env.ctx, &coin(0x77)).is_ok());
    // Кошелёк свободен: продажа другой сделки уходит сразу, с тем же nonce, тем же строителям. Цепь включает её, когда она
    // отправлена: раньше узел сцены отдал бы занятый nonce и по самому кругу. Ответ с задержкой — слежение начнётся после этого.
    w.delay_ms.store(300, Ordering::SeqCst);
    let sale = tokio::spawn({
        let (env, nonces) = (env.clone(), nonces.clone());
        async move { swap_of(&env, &nonces, Side::Sell, 0x31).await }
    });
    assert!(posts_until(&w, 10).await.iter().all(|(id, _)| id != "ethereum_public"));
    *w.fate.lock().unwrap() = Fate::Included;
    let sale = sale.await.unwrap().unwrap_or_else(|e| panic!("продажа: {}", e.message));
    assert_eq!((sale.chain.outcome, sale.chain.nonce), (TxOutcome::Included, done.chain.nonce));
}

/// Строка попыток круга после перезапуска: сделка есть, монеты покупки нет — стоп на базовую монету не встанет.
#[tokio::test]
async fn restarted_cycle_names_no_coin() {
    let (_w, _, env, _) = scene(BSC, "cycle-row").await;
    let hash = B256::repeat_byte(3);
    let row = |side| Cancels {
        deal: Some("круг627".into()),
        req: serde_json::to_string(&TradeRequest { side, ..request(&env) }).ok(),
        closed: Some(HEAD + 1),
        ..Cancels::restart(None, 7, hash)
    };
    let miss = closed_row::find(&row(Side::Sell), 7, hash).unwrap().0;
    assert_eq!((miss.deal.as_str(), miss.coin.as_str(), miss.ticker.as_str()), ("круг627", "", ""));
    assert_eq!(closed_row::find(&row(Side::Buy), 7, hash).unwrap().0.ticker, "DMTR");
}
