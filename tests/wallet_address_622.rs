//! Файл: tests/wallet_address_622.rs
//! Что проверяет: решение 622 (К23) — адрес кошелька в записи после «перезапуска» (стенд wallet_address_622_common):
//! - до пароля пул читается под адресом из записи, а деньги (адрес депозита, подпись, очередь) — SecretsLocked;
//! - после пароля адрес тот же — ничего не снято и не перечитано;
//! - адрес другой — подписи нет, пока прочитанное не снято; начатое чтение итог не отдаёт; список подписан снова; запись
//!   исправлена, в журнале предупреждение; ключа в журнале и истории нет.
//!
//! Мёртвый узел, зависшая база и вселенная — tests/wallet_address_622_gate.rs. Кто вызывает: cargo test.

mod native_common;
mod wallet_address_622_common;

use std::sync::atomic::Ordering;

use arb::api::wallet_address;
use arb::core::types::DexAccountId;
use arb::gateway::errors::ErrorCode;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::load_epoch;
use arb::venues::bsc_dex::wallet::{read_address::read_address, signer};
use serde_json::json;
use wallet_address_622_common::*;

/// Прочитанный пул в реестре рынка.
fn read_pool(p: &Parts) {
    p.registry.put(native_common::entry("pancakeswap_v2", None));
    assert_eq!(p.registry.all().len(), 1);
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
    let node = node().await;
    market(&st, &p, &node, 5000).await;
    let before = node.asked.load(Ordering::SeqCst);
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
    let rows = journal_has(&st, "пулы перечитаны под адресом ключа").await;
    assert!(node.asked.load(Ordering::SeqCst) > before);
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
