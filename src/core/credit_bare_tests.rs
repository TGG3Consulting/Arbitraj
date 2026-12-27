//! Файл: core/credit_bare_tests.rs
//! Что проверяет: проверка механизма — решение 715: событие биржи с одним тикером закрывает ожидание возврата только при точном
//! совпадении (credit_bare.rs), через настоящий вход ядра credit_event::on_change. Суммы условные; вид события — balanceUpdate Binance.
//! Кто вызывает: cargo test. От чего зависит: credit_event.rs, credit_watch.rs, test_core.rs.

use rust_decimal::Decimal;
use serde_json::json;

use crate::core::credit_watch::{Ticket, register};
use crate::core::engine::Core;
use crate::core::types::{Asset, BalanceChange, BalanceKind, ChainId, VenueId};
use crate::settings::scope::Scope;

const WAIT: &str = "103.86";

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// USDT сети; адрес у каждой сети свой.
fn usdt(net: &str, byte: u8) -> Asset {
    Asset {
        ticker: "USDT".into(),
        chain: Some(ChainId(net.into())),
        contract: Some(alloy_primitives::Address::repeat_byte(byte)),
    }
}

async fn core(name: &str) -> Core {
    let dir = std::env::temp_dir().join(format!("arb-bare-715-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = crate::core::test_core::open(&dir).await;
    for (k, x) in [("transfer.credit_amount_tolerance_pct", json!("1")), ("transfer.credit_by_event", json!(true))] {
        let at = Scope::Venue("binance".into());
        core.inner.deps.settings.set(k, at, Some(x), "тест").await.unwrap();
    }
    core
}

/// Возврат `sum` на Binance; `sent` — хеш вывода уже известен.
fn wait(core: &Core, id: &str, a: &Asset, sum: &str, sent: bool) -> Ticket {
    let t = register(core, id, &v("mexc"), &v("binance"), a, d(sum));
    if sent {
        assert!(t.set_tx(&format!("0x{id}")).is_empty());
    }
    t
}

/// Событие Binance: тикер и сумма.
async fn came(core: &Core, sum: &str, ago_s: i64) {
    let b = BalanceChange {
        log_index: None,
        venue: v("binance"),
        asset: Asset { ticker: "USDT".into(), chain: None, contract: None },
        delta: d(sum),
        kind: BalanceKind::Deposit,
        own: false,
        tx_hash: None,
        at: chrono::Utc::now() - chrono::Duration::seconds(ago_s),
        source: "balanceUpdate".into(),
        account: None,
    };
    crate::core::credit_event::on_change(core, b).await;
}

#[tokio::test]
async fn the_only_return_with_the_exact_sum_is_credited_by_the_event() {
    let c = core("one").await;
    let t = wait(&c, "715a", &usdt("ethereum", 1), WAIT, true);
    came(&c, WAIT, 0).await;
    assert_eq!(t.closing().map(|b| b.delta), Some(d(WAIT)));
    // То же ожидание второй раз не закрывается: событие уже есть.
    came(&c, WAIT, 0).await;
    assert!(t.has_event());
}

#[tokio::test]
async fn anything_less_than_a_full_match_is_left_to_the_status_poll() {
    let c = core("not").await;
    let eth = usdt("ethereum", 1);
    let t = wait(&c, "715b", &eth, WAIT, true);
    came(&c, "103.860001", 0).await;
    assert!(!t.has_event(), "сумма не та, хотя в пределах допуска");
    // Решение 736: событие не закрыло ожидание, но разбудило проверку статуса по хешу — срока опроса никто не ждёт.
    let woken = tokio::time::timeout(std::time::Duration::from_secs(1), t.wake.notified()).await;
    assert!(woken.is_ok(), "проверка по хешу не разбужена");
    came(&c, WAIT, 3600).await;
    assert!(!t.has_event(), "событие раньше вывода");
    // Второе ожидание того же тикера — в другой или в той же сети, с другой суммой — делает событие неоднозначным.
    for (id, a) in [("715c", usdt("bsc", 2)), ("715d", eth.clone())] {
        let other = wait(&c, id, &a, "7.53", true);
        came(&c, WAIT, 0).await;
        assert!(!t.has_event() && !other.has_event(), "{id}");
    }
    drop(t);
    let t = wait(&c, "715e", &eth, WAIT, false);
    came(&c, WAIT, 0).await;
    assert!(!t.has_event(), "вывод ещё не в сети");
}
