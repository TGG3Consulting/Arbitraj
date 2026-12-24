//! Файл: tests/lunar_tip_628.rs
//! Что проверяет: решение 628 — предел чаевых пула LunarBase и сообщение о смене реализации:
//! - слово хранилища читается верно, а контракт ведёт себя по нему (tests/data/lunarbase_2026-12-24/tips.json);
//! - план: чаевые ровно на пределе — пул берётся, выше на 1 wei — нет, причина словами (BSC — цена газа legacy, Base —
//!   send.tip_mode); пулы без предела цену газа не спрашивают;
//! - отправка: судится сама транзакция — чаевые, поднятые после котировки, обмен не отправляют;
//! - сообщение: одно на новую реализацию, с сетью и адресами; уходит без настройки, «нет» его выключает.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/native_common, запись выше.

mod native_common;

use alloy_primitives::{Address, B256, U256};
use arb::core::types::{OraclePmmData, PoolState};
use arb::gateway::core_out_must::MustOut;
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use arb::notify::dispatch::Notifier;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::{solidly_gate, tip_gate};
use arb::venues::bsc_dex::pools::impl_change;
use arb::venues::bsc_dex::pools::lunar::tip;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::gas::GasPrice;
use arb::venues::bsc_dex::send::stats::Stats;
use arb::venues::bsc_dex::send::tx_1559::Fees;
use arb::venues::bsc_dex::send::tx_price::TxPrice;
use arb::venues::bsc_dex::wallet::persist;
use serde_json::{Value, json};

fn record(net: &str) -> Value {
    let all: Value = serde_json::from_str(include_str!("data/lunarbase_2026-12-24/tips.json")).unwrap();
    all[net].clone()
}

fn word(v: &Value) -> B256 {
    v.as_str().unwrap().parse().unwrap()
}

/// Предел чаевых записи сети.
fn limit(net: &str) -> u64 {
    tip::limit(word(&record(net)["word"])).unwrap().unwrap()
}

/// Пул LunarBase с этим пределом.
fn pool(tip_limit: Option<u64>) -> Entry {
    let mut e = native_common::entry("lunarbase", None);
    e.pool.state = PoolState::OraclePmm(Box::new(OraclePmmData { feasible: true, tip_limit, ..Default::default() }));
    e
}

async fn set(ctx: &Ctx, rows: &[(&str, Value)]) {
    for (k, v) in rows {
        ctx.settings.set(k, Scope::Venue(ctx.place.id.into()), Some(v.clone()), "тест").await.unwrap();
    }
}

async fn bsc(tag: &str) -> Ctx {
    let ctx = native_common::ctx(tag).await;
    set(&ctx, &[("dex.chain", json!("bsc")), ("dex.evm_chain_id", json!(56)), ("dex.gas_mode", json!("legacy"))]).await;
    ctx
}

#[test]
fn storage_word_is_the_limit_the_contract_follows() {
    for net in ["base", "bsc"] {
        let r = record(net);
        assert_eq!(word(&r["slot"]), tip::WORD);
        assert_eq!(limit(net), r["limit_wei"].as_u64().unwrap());
        let rows = r["quotes"].as_array().unwrap();
        let n = |v: &Value| v.as_str().unwrap().parse::<U256>().unwrap();
        let free = n(&rows[0]["quote"]);
        for q in rows {
            let worse = tip::limit(word(&q["word"])).unwrap().is_some_and(|l| n(&q["tip_wei"]) > U256::from(l));
            assert_eq!(n(&q["quote"]) < free, worse, "{net} {q}");
        }
        // Крутизна 0 — надбавки нет, предела тоже.
        assert!(rows.iter().any(|q| tip::limit(word(&q["word"])) == Ok(None)));
    }
    // Пустое слово — чужая раскладка хранилища, а не «надбавки нет».
    assert!(tip::limit(B256::ZERO).is_err());
}

#[tokio::test]
async fn plan_above_the_limit_leaves_the_pool_out() {
    let ctx = bsc("628-plan").await;
    let max = limit("bsc");
    let e = pool(Some(max));
    let none = || None;
    assert_eq!(tip_gate::by_price(&ctx, none, &e, U256::from(max)), None);
    let why = tip_gate::by_price(&ctx, none, &e, U256::from(max + 1)).unwrap();
    assert!(why.contains("чаевые сделки 100000001 wei выше предела пула 100000000 wei"), "{why}");
    let free = pool(None);
    assert_eq!(tip_gate::by_price(&ctx, none, &free, U256::MAX), None);
    let route = solidly_gate::reason(&ctx, &GasPrice::default(), [&free, &e], U256::from(max + 1)).unwrap();
    assert!(route.starts_with("lunarbase ") && route.ends_with(&why), "{route}");
    assert_eq!(tip_gate::least([&free, &e, &pool(Some(7))]), Some(7));

    // Base: судятся чаевые, а не вся цена газа (база блока — отдельно).
    let base = ctx.for_place("base_dex");
    let rows = [
        ("dex.chain", json!("base")),
        ("dex.evm_chain_id", json!(8453)),
        ("dex.gas_mode", json!("op_stack_eip1559")),
        ("send.tip_mode", json!("fixed")),
        ("send.priority_fee_gwei", json!("0.0087")),
    ];
    set(&base, &rows).await;
    let e = pool(Some(limit("base")));
    let block = U256::from(10u64).pow(U256::from(9u8));
    let at = |tip: u64| tip_gate::by_price(&base, || Some(block), &e, block + U256::from(tip));
    assert_eq!(at(8_700_000), None);
    set(&base, &[("send.priority_fee_gwei", json!("0.0088"))]).await;
    let why = at(8_800_000).unwrap();
    assert!(why.contains("8800000 wei выше предела пула 8700000 wei"), "{why}");
}

#[tokio::test]
async fn sending_judges_the_tip_of_the_transaction_itself() {
    let ctx = bsc("628-send").await;
    let max = limit("base");
    let price = |tip: u64| TxPrice::Eip1559(Fees { max_fee: u128::from(u64::MAX), tip: u128::from(tip) }, U256::from(5_000_000u64));
    tip_gate::sending(&ctx, &price(max), Some(max)).unwrap();
    tip_gate::sending(&ctx, &price(u64::MAX), None).unwrap();
    // Доля прибыли подняла чаевые после котировки.
    let e = tip_gate::sending(&ctx, &price(max + 1), Some(max)).unwrap_err();
    assert_eq!(e.code, ErrorCode::NoRoute);
    assert!(e.message.contains("обмен не отправлен"), "{}", e.message);
    let legacy = TxPrice::Legacy(U256::from(max + 1));
    assert_eq!(tip_gate::sending(&ctx, &legacy, Some(max)).unwrap_err().code, ErrorCode::NoRoute);
}

#[tokio::test]
async fn implementation_change_is_told_once_and_without_settings() {
    let ctx = bsc("628-impl").await;
    let [proxy, old, new, newer] = [1u8, 2, 3, 4].map(|n| Address::repeat_byte(0x60 + n));
    // Подписки ещё не было — отметки нет, скажет следующая сверка.
    impl_change::told(&ctx, "lunarbase-bsc", proxy, new, old);
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let stats = Stats::default();
    stats.set_out(MustOut::new(tx, &ctx.settings, &ctx.journal));
    persist::set_stats(&ctx.venue().0, stats);
    for got in [new, new, newer, newer] {
        impl_change::told(&ctx, "lunarbase-bsc", proxy, got, old);
    }
    let mut seen = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        let MarketEvent::Notice { venue, code, text } = ev else { panic!("не уведомление") };
        assert_eq!((venue, code.as_str()), (ctx.venue(), impl_change::CODE));
        seen.push(text);
    }
    assert_eq!(seen.len(), 2, "{seen:?}");
    for (text, got) in seen.iter().zip([new, newer]) {
        for part in ["lunarbase-bsc", "сеть BSC", "Закрыто", &format!("{old:#x}"), &format!("{got:#x}")] {
            assert!(text.contains(part), "нет «{part}»: {text}");
        }
    }
    let n = Notifier {
        http: ctx.http.clone(),
        settings: ctx.settings.clone(),
        vault: ctx.vault.clone(),
        journal: ctx.journal.clone(),
    };
    assert!(n.allows(impl_change::CODE, Some("bsc_dex")));
    assert!(!n.allows("dex.pool_unread", Some("bsc_dex")), "прочие события — только включённые");
    let event = Scope::Event(impl_change::CODE.into());
    ctx.settings.set("notify.event.enabled", event, Some(json!(false)), "тест").await.unwrap();
    assert!(!n.allows(impl_change::CODE, Some("bsc_dex")));
}
