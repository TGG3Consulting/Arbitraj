//! Файл: tests/permit2_ahead_595.rs
//! Что делает: решение 595 — разрешение Permit2, которое истечёт до продажи, продлевается заранее. Факт — срок
//! разрешения сделки FOREST 15.11.2026 (0x6af5f951 из отката AllowanceExpired журнала, как tests/permit2_303.rs): за 100 с
//! до него проверяются сумма и срок продления, запас, бесконечная старая сумма, «новое тоже не доживёт» (одна строка
//! журнала) и место в очереди кошелька: отправка другой сделки между сборкой и местом — сборка заново.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::wallet::{approve, approve_ahead, nonce}, arb::secrets,
//! tests/route_common (настройки на настоящей SQLite).

mod route_common;

use std::cell::Cell;

use alloy_primitives::{Address, U256, address};
use serde_json::json;
use zeroize::Zeroizing;

use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::{Ctx, SECRET_WALLET_KEY};
use arb::venues::bsc_dex::wallet::approve::{Approval, Read, lacking};
use arb::venues::bsc_dex::wallet::approve_ahead::{futile, place, scope};
use arb::venues::bsc_dex::wallet::nonce::Nonces;

/// Срок разрешения сделки FOREST и «сейчас» за 100 с до него.
const EXPIRES: u64 = 0x6af5f951;
const NOW: u64 = EXPIRES - 100;

const TOKEN: Address = address!("0x00000000000000000000000000000000000000c1");
const PERMIT2: Address = address!("0x00000000000000000000000000000000000000c2");
const UR: Address = address!("0x00000000000000000000000000000000000000c3");

const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};
const KEY: &str = "0x4646464646464646464646464646464646464646464646464646464646464646";

/// Окружение с ключом кошелька (чтобы очередь выдала место Slot); узла нет — ни один путь теста к нему не ходит.
async fn ctx(unlimited: bool) -> Ctx {
    let c = route_common::ctx().await;
    c.vault
        .create(Zeroizing::new("pw".into()), KDF)
        .await
        .unwrap();
    c.vault
        .change(
            Zeroizing::new("pw".into()),
            SECRET_WALLET_KEY,
            Some(Zeroizing::new(KEY.into())),
            KDF,
        )
        .await
        .unwrap();
    for (n, val) in [
        ("dex.approve_unlimited", json!(unlimited)),
        ("dex.permit2_expiration_s", json!(3600)),
    ] {
        let s = Scope::Venue("bsc_dex".into());
        c.settings.set(n, s, Some(val), "тест").await.unwrap();
    }
    // Решение 132: очередь выдаёт место только кошельку счёта — кошелёк с этим секретом и окружение на его счёт.
    let a = c.settings.accounts();
    let id = a.reserve_id().await.unwrap();
    a.add(&id, "тест", SECRET_WALLET_KEY, "bsc_dex", "тест")
        .await
        .unwrap();
    c.with_account(&id)
}

/// Живое разрешение FOREST: ERC-20 на Permit2 без ограничения, Permit2 — на сумму.
fn live(permit2: U256) -> Read {
    Read {
        erc20: U256::MAX,
        permit2,
        expiration: EXPIRES,
    }
}

fn ask(c: &Ctx, r: &Read, amount: u64) -> Vec<Approval> {
    lacking(c, r, (TOKEN, PERMIT2, UR), U256::from(amount), NOW).unwrap()
}

/// Слово аргументов вызова approve(token, spender, amount, expiration).
fn word(a: &Approval, i: usize) -> U256 {
    assert_eq!(a.0, PERMIT2);
    U256::from_be_slice(&a.1[4 + 32 * i..4 + 32 * (i + 1)])
}

fn max160() -> U256 {
    (U256::from(1u8) << 160) - U256::from(1u8)
}

/// T-D1, T-D2: до срока 100 с — запас 200 с продлевает, запас 99 с и отсутствие признака — нет.
#[tokio::test]
async fn renews_only_what_will_not_live_to_the_sale() {
    let c = ctx(true).await;
    let r = live(max160());
    assert!(ask(&c, &r, 50).is_empty(), "без признака — как раньше");
    let (out, useless) = scope(200, async { ask(&c, &r, 50) }).await;
    assert_eq!((out.len(), useless), (1, false));
    assert_eq!(word(&out[0], 2), max160());
    assert_eq!(word(&out[0], 3), U256::from(NOW + 3600));
    for margin in [0, 99] {
        let (out, useless) = scope(margin, async { ask(&c, &r, 50) }).await;
        assert!(out.is_empty() && !useless, "запас {margin}");
    }
}

/// T-D3, Р7: сумма продления не меньше живой; старая бесконечность при dex.approve_unlimited = нет не продлевается.
#[tokio::test]
async fn renewal_keeps_the_live_amount() {
    let c = ctx(false).await;
    let (out, _) = scope(200, async { ask(&c, &live(U256::from(500u64)), 50) }).await;
    assert_eq!(out.len(), 1);
    assert_eq!(word(&out[0], 2), U256::from(500u64));
    // Живой суммы не хватает — недостающее, как раньше: ровно сумма сделки.
    let (out, _) = scope(200, async { ask(&c, &live(U256::from(500u64)), 501) }).await;
    assert_eq!(word(&out[0], 2), U256::from(501u64));
    let (out, useless) = scope(200, async { ask(&c, &live(max160()), 50) }).await;
    assert!(out.is_empty() && !useless);
}

/// T-D5: запас не меньше срока нового разрешения — не продлеваем, одна строка журнала на две сделки.
#[tokio::test]
async fn useless_renewal_is_silent() {
    let c = ctx(true).await;
    for _ in 0..2 {
        let (out, useless) = scope(3600, async { ask(&c, &live(max160()), 50) }).await;
        assert!(out.is_empty() && useless);
        futile(&c, UR, 3600, 3600).await;
    }
    let rows = c.journal.list(50, None).await.unwrap();
    assert_eq!(rows.iter().filter(|e| e.kind == "dex.approve_ahead").count(), 1);
    // Недостающее сейчас (срок вышел) остаётся недостающим и при большом запасе.
    let dead = Read {
        expiration: NOW,
        ..live(max160())
    };
    let (out, _) = scope(3600, async { ask(&c, &dead, 50) }).await;
    assert_eq!(out.len(), 1);
}

/// Р6: место в очереди без чтений — «следующий nonce» тот же, что до сборки; сменился — сборка заново один раз.
#[tokio::test]
async fn place_rebuilds_when_the_wallet_has_sent() {
    let c = ctx(false).await;
    let nonces = Nonces::default();
    let one = || ask(&c, &live(U256::from(10u64)), 50);
    // Никто не отправлял — одна сборка.
    let n = Cell::new(0u32);
    let got = place(&c, &nonces, "A", || {
        n.set(n.get() + 1);
        async { Ok(one()) }
    });
    let (slot, approvals) = got.await.unwrap().unwrap();
    assert_eq!((n.get(), approvals.len()), (1, 1));
    // Во время сборки «B» в блок вошла транзакция кошелька («A»): вторая сборка видит её разрешение — слать нечего.
    let slot = Cell::new(Some(slot));
    let n = Cell::new(0u32);
    let sent = || {
        n.set(n.get() + 1);
        slot.take().map(|s| s.hold().consumed(6)).is_some()
    };
    let got = place(&c, &nonces, "B", || async {
        let first = sent();
        Ok(if first { one() } else { Vec::new() })
    });
    assert!(got.await.unwrap().is_none());
    assert_eq!(n.get(), 2);
    // Кошелёк отправляет во время каждой сборки — ничего не шлём, место свободно.
    let next = Cell::new(10u64);
    let got = place(&c, &nonces, "C", || async {
        let s = nonces.acquire(&c).await?;
        next.set(next.get() + 1);
        s.hold().consumed(next.get());
        Ok(one())
    });
    assert!(got.await.unwrap().is_none());
    assert_eq!(next.get(), 12);
    assert!(!nonces.busy());
}
