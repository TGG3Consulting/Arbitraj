//! Файл: tests/wallet_address_622_gate.rs
//! Что проверяет: решение 622 (К23), отказы вокруг исправления чужого адреса (стенд wallet_address_622_common):
//! - мёртвый узел одной сети держит подпись только на своей площадке, на другой она открывается;
//! - база зависла — память уже верна, подпись открыта, запись ляжет позже;
//! - пулы вселенной DEX ↔ DEX сняты, её сеанс собирается заново;
//! - повторная подписка не вышла, dex.verify_retry_s не задана — рынок поднимается сам, когда узел ожил.
//!
//! Кто вызывает: cargo test.

mod native_common;
mod wallet_address_622_common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use arb::api::state::AppState;
use arb::api::wallet_address;
use arb::gateway::contract::Venue;
use arb::gateway::errors::ErrorCode;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::wallet::{read_address::read_address, signer};
use wallet_address_622_common::*;

/// Перезапуск с чужим адресом в базе; под ним прочитан пул рынка. Возвращает: состояние, части, id кошелька.
async fn restarted(d: &std::path::Path) -> (AppState, Parts, String) {
    let id = first(d).await;
    foreign(d);
    let (st, p) = start(d).await;
    read_address(&p.ctx).unwrap();
    p.registry.put(native_common::entry("pancakeswap_v2", None));
    (st, p, id)
}

/// Ждёт, пока кошелёк сможет подписывать в окружении (≤ 5 с).
async fn opens(ctx: &Ctx) {
    let wait = async {
        while signer::signer(ctx).is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), wait).await.expect("подпись не открылась");
}

#[tokio::test]
async fn dead_node_of_one_network_does_not_hold_the_other() {
    let d = dir("nets");
    let (st, p, id) = restarted(&d).await;
    let base = Parts::new(p.ctx.for_place("base_dex"));
    let dex = Arc::new(BscDex::of(base.clone()));
    st.registry.register(dex.clone()).await;
    base.registry.put(native_common::entry("pancakeswap_v2", None));
    // Узел Base принимает соединение и молчит: подписка Base держит свою площадку.
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    settings(&st, "base_dex", ("base", 8453), &url, 5000).await;
    let stuck = tokio::spawn(async move { dex.subscribe_market(usdt(), vec![], sink()).await });
    let _silent = tokio::time::timeout(Duration::from_secs(10), socket.accept()).await.expect("Base не спросила узел");
    st.vault.unlock(pw()).await.unwrap();
    wallet_address::spawn(&st);
    opens(&p.ctx.with_account(&id)).await;
    assert!(p.registry.all().is_empty());
    let e = signer::signer(&base.ctx.with_account(&id)).map(|_| ()).unwrap_err();
    assert_eq!(e.code, ErrorCode::StaleData, "{}", e.message);
    assert_eq!(base.registry.all().len(), 1, "Base своё ещё не сняла");
    stuck.abort();
    opens(&base.ctx.with_account(&id)).await;
    assert!(base.registry.all().is_empty());
}

#[tokio::test]
async fn stuck_database_does_not_hold_the_signature() {
    let d = dir("db");
    let (st, p, id) = restarted(&d).await;
    let lock = rusqlite::Connection::open(d.join("t.sqlite")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    st.vault.unlock(pw()).await.unwrap();
    let work = {
        let st = st.clone();
        tokio::spawn(async move { wallet_address::check(&st).await })
    };
    opens(&p.ctx.with_account(&id)).await;
    assert_eq!(st.settings.accounts().wallet(&id).unwrap().address.as_deref(), Some(ADDR));
    let saved = |c: &rusqlite::Connection| -> String {
        c.query_row("SELECT address FROM dex_wallets", [], |r| r.get(0)).unwrap()
    };
    assert_eq!(saved(&lock), OTHER, "база ещё занята");
    lock.execute_batch("ROLLBACK").unwrap();
    work.await.unwrap();
    assert_eq!(saved(&lock), ADDR);
}

#[tokio::test]
async fn universe_pools_are_dropped_and_its_session_restarts() {
    let d = dir("universe");
    let (st, p, id) = restarted(&d).await;
    let u = p.universe();
    u.reg.put(native_common::entry("pancakeswap_v3", Some(500)));
    assert_eq!(u.reg.all().len(), 1);
    let mut links = p.market_link.watch();
    links.borrow_and_update();
    st.vault.unlock(pw()).await.unwrap();
    wallet_address::check(&st).await;
    assert!(u.reg.all().is_empty(), "пул вселенной, прочитанный под чужим адресом, снят");
    assert!(links.has_changed().unwrap(), "сеанс вселенной собирается заново");
    assert!(signer::signer(&p.ctx.with_account(&id)).is_ok());
}

#[tokio::test]
async fn market_comes_back_by_itself_without_the_retry_setting() {
    let d = dir("retry");
    let (st, p, id) = restarted(&d).await;
    let node = node().await;
    market(&st, &p, &node, 1000).await;
    assert!(p.ctx.int("dex.verify_retry_s").is_err(), "срок не задан");
    node.dead.store(true, Ordering::SeqCst);
    st.vault.unlock(pw()).await.unwrap();
    wallet_address::check(&st).await;
    // Прочитанное снято, подпись открыта, но узел мёртв — подписка ждёт повтора.
    assert!(signer::signer(&p.ctx.with_account(&id)).is_ok());
    journal_has(&st, "пулы ещё не перечитаны").await;
    node.dead.store(false, Ordering::SeqCst);
    journal_has(&st, "пулы перечитаны под адресом ключа").await;
}
