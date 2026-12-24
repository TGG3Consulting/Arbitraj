//! Файл: tests/wallet_address_622.rs
//! Что проверяет: решение 622 (К23) — адрес кошелька в записи после «перезапуска» (стенд wallet_address_622_common):
//! - до пароля пул читается под адресом из записи, а деньги (адрес депозита, подпись, очередь) — SecretsLocked;
//! - после пароля адрес тот же — ничего не снято и не перечитано;
//! - адрес другой — подписи нет, пока прочитанное не снято; начатое чтение итог не отдаёт; список подписан снова; запись
//!   исправлена, в журнале предупреждение; ключа в журнале и истории нет.
//!
//! Узел — петля: eth_chainId и eth_blockNumber, прочее — ошибка. Кто вызывает: cargo test.

mod native_common;
mod wallet_address_622_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use arb::api::wallet_address;
use arb::core::types::{Asset, DexAccountId};
use arb::gateway::contract::Venue;
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::load_epoch;
use arb::venues::bsc_dex::wallet::{read_address::read_address, signer};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use wallet_address_622_common::{ADDR, KEY, OTHER, dir, first, foreign, pw, start};

/// Прочитанный пул в реестре рынка.
fn read_pool(p: &Parts) {
    p.registry.put(native_common::entry("pancakeswap_v2", None));
    assert_eq!(p.registry.all().len(), 1);
}

/// Узел-петля. Возвращает: адрес, сколько раз спросили номер блока при подписке.
async fn node() -> (String, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let n = asked.clone();
    let answer = move |Json(b): Json<Value>| {
        let body = match b["method"].as_str() {
            Some("eth_chainId") => {
                n.fetch_add(1, Ordering::SeqCst);
                json!({"jsonrpc": "2.0", "id": b["id"], "result": "0x38"})
            }
            Some("eth_blockNumber") => json!({"jsonrpc": "2.0", "id": b["id"], "result": "0x7b936ae"}),
            _ => json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32601, "message": "method not found"}}),
        };
        async move { Json(body) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(answer))).await.unwrap() });
    (url, asked)
}

#[tokio::test]
async fn same_address_reads_before_the_password_and_nothing_is_reread() {
    let d = dir("same");
    let id = first(&d).await;
    let (st, p) = start(&d).await;
    let ctx = &p.ctx;
    // До пароля: чтение пула — под адресом из записи, деньги — только от ключа.
    assert_eq!(read_address(ctx).unwrap(), ADDR.parse::<alloy_primitives::Address>().unwrap());
    let own = ctx.with_account(&id);
    for e in [
        signer::address(&own).map(|_| ()).unwrap_err(),
        signer::sign(&own, alloy::consensus::TxLegacy::default()).map(|_| ()).unwrap_err(),
        p.bound(&id).nonces.acquire_as(&own, "тест", "").await.map(|_| ()).unwrap_err(),
    ] {
        assert_eq!(e.code, ErrorCode::SecretsLocked, "{}", e.message);
    }
    let dex = st.registry.get_as(&ctx.venue(), Some(&DexAccountId(id.clone()))).await.unwrap();
    assert_eq!(dex.wallet_address().await.unwrap_err().code, ErrorCode::SecretsLocked);
    read_pool(&p);
    let seen = load_epoch::now(ctx);
    st.vault.unlock(pw()).await.unwrap();
    wallet_address::check(&st).await;
    // Адрес тот же: пул на месте, начатые чтения годны, подпись открыта.
    assert_eq!(p.registry.all().len(), 1);
    assert!(load_epoch::moved(ctx, seen).is_none());
    assert!(signer::signer(&own).is_ok());
}

#[tokio::test]
async fn foreign_address_blocks_the_signature_until_pools_are_dropped() {
    let d = dir("other");
    let id = first(&d).await;
    foreign(&d);
    let (st, p) = start(&d).await;
    let ctx = &p.ctx;
    let (url, asked) = node().await;
    let own = Scope::Venue("bsc_dex".into());
    for (k, scope, v) in [
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(10000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("venue.quote_asset", own.clone(), json!("USDT")),
        ("dex.chain", own.clone(), json!("bsc")),
        ("dex.evm_chain_id", own.clone(), json!(56)),
        ("dex.pools_per_sub", own.clone(), json!(50)),
        ("bsc.blocks_poll_ms", own.clone(), json!(200)),
        ("feed.stale_after_ms", own.clone(), json!(5000)),
        ("bsc.node_http_rps", own.clone(), json!(100)),
        ("bsc.node_http_url", own.clone(), json!(url)),
    ] {
        ctx.settings.set(k, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{k}: {e}"));
    }
    let usdt = Asset { chain: None, ticker: "USDT".into(), contract: Some(native_common::USDT) };
    let (out, mut events) = mpsc::channel(256);
    tokio::spawn(async move { while events.recv().await.is_some() {} });
    let dex = st.registry.get(&ctx.venue()).await.unwrap();
    dex.subscribe_market(vec![usdt], out).await.unwrap();
    let before = asked.load(Ordering::SeqCst);
    assert_ne!(read_address(ctx).unwrap(), ADDR.parse::<alloy_primitives::Address>().unwrap());
    read_pool(&p);
    let seen = load_epoch::now(ctx);
    st.vault.unlock(pw()).await.unwrap();
    // Пароль введён, сверки ещё не было: адрес — уже от ключа, подписи нет.
    let bound = ctx.with_account(&id);
    assert_eq!(signer::address(&bound).unwrap(), ADDR.parse::<alloy_primitives::Address>().unwrap());
    let e = signer::signer(&bound).map(|_| ()).unwrap_err();
    assert_eq!(e.code, ErrorCode::StaleData, "{}", e.message);
    wallet_address::check(&st).await;
    assert!(p.registry.all().is_empty(), "пул, прочитанный под чужим адресом, снят");
    assert_eq!(load_epoch::moved(ctx, seen).unwrap().code, ErrorCode::StaleData);
    assert_eq!(st.settings.accounts().wallet(&id).unwrap().address.as_deref(), Some(ADDR));
    assert!(signer::signer(&bound).is_ok());
    // Тот же список подписан снова: площадка ещё раз сверила сеть узла и записала итог.
    let again = async {
        loop {
            let rows = st.journal.list(1000, None).await.unwrap();
            if json!(rows).to_string().contains("пулы перечитаны под адресом ключа") {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let rows = tokio::time::timeout(Duration::from_secs(20), again).await.expect("пулы не перечитаны");
    assert!(asked.load(Ordering::SeqCst) > before);
    let history = st.settings.accounts().history(100).await.unwrap();
    let text = format!("{}{}", json!(rows), json!(history));
    assert!(text.contains(&format!("в записи был адрес {OTHER}")), "нет предупреждения");
    assert!(!text.to_lowercase().contains(KEY), "ключ в журнале или истории");
}

#[tokio::test]
async fn foreign_address_nobody_read_with_drops_nothing() {
    let d = dir("unread");
    let id = first(&d).await;
    foreign(&d);
    let (st, p) = start(&d).await;
    read_pool(&p);
    st.vault.unlock(pw()).await.unwrap();
    wallet_address::check(&st).await;
    assert_eq!(p.registry.all().len(), 1, "под адресом из записи не читали — снимать нечего");
    assert_eq!(st.settings.accounts().wallet(&id).unwrap().address.as_deref(), Some(ADDR));
}
