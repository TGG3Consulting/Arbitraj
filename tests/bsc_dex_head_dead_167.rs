//! TASKS (решение 282, открыто п. 1): узел не отвечает уже при подписке DEX — уведомление (node/head_dead.rs).
//! Отказ узла — настоящая ошибка соединения с закрытым портом 127.0.0.1:1 (reqwest), ответ узла — записанный номер
//! блока eth_getBlockByNumber 2026-10-25 (tests/data/receipts_2026-10-25/responses.json, как в bsc_dex_head_stall.rs).
//! Проверяется: без bsc.node_stall_alert_s — ни события, ни журнала; с ним — одно dex.node_stalled на серию отказов и
//! одно dex.node_resumed, когда узел ответил; события нет в канале — «сообщено» не ставится, после канала — одно.
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::node::head_dead::decide;
use arb::venues::bsc_dex::node::head_stall::{CODE_RESUMED, CODE_STALLED, SETTING, Stall};

async fn ctx(tag: &str) -> Ctx {
    let d = std::env::temp_dir().join(format!("arb-head-dead-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    Ctx {
        raw: RawLog::start(d.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: arb::venues::bsc_dex::ctx::Place::BSC,
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    }
}

/// Записанный номер блока (первый ответ eth_getBlockByNumber записи 2026-10-25).
fn block() -> u64 {
    let raw = std::fs::read_to_string("tests/data/receipts_2026-10-25/responses.json").unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    let n = v["results"].as_array().unwrap().iter()
        .filter(|r| r["request"]["method"] == "eth_getBlockByNumber")
        .find_map(|r| r["response"]["result"]["number"].as_str())
        .unwrap();
    u64::from_str_radix(n.trim_start_matches("0x"), 16).unwrap()
}

/// Настоящий отказ соединения (закрытый порт) — как ошибка узла шлюза.
async fn refused() -> GatewayResult<u64> {
    let e = reqwest::Client::new().post("http://127.0.0.1:1").send().await.unwrap_err();
    Err(GatewayError::new(ErrorCode::Unreachable, None, format!("Узел: {e}")))
}

async fn said(ctx: &Ctx) -> Vec<String> {
    let all = ctx.journal.list(200, None).await.unwrap();
    all.into_iter().filter(|e| e.kind == "venue.head_stall").map(|e| e.message).collect()
}

#[test]
fn transitions() {
    assert_eq!(decide(false, false, false), (false, None));
    assert_eq!(decide(false, false, true), (true, Some(true)));
    assert_eq!(decide(true, false, true), (true, None));
    assert_eq!(decide(true, true, true), (false, Some(false)));
    assert_eq!(decide(false, true, true), (false, None));
    assert_eq!(decide(true, true, false), (false, None));
}

#[tokio::test]
async fn one_event_each_way() {
    let ctx = ctx("one").await;
    let st = Stall::default();
    assert!(st.at_subscribe(&ctx, refused().await).await.is_err());
    assert!(said(&ctx).await.is_empty(), "порог не задан — как раньше");
    ctx.settings.set(SETTING, Scope::Global, Some(json!(60)), "тест").await.unwrap();
    // Канала ядру ещё нет: «сообщено» не ставится, журнал — одна запись на переход.
    assert!(st.at_subscribe(&ctx, refused().await).await.is_err());
    let (tx, mut rx) = mpsc::channel(8);
    st.set_out(tx);
    for _ in 0..3 {
        assert!(st.at_subscribe(&ctx, refused().await).await.is_err());
    }
    let MarketEvent::Notice { code, text, .. } = rx.try_recv().unwrap() else { panic!("не Notice") };
    assert_eq!(code, CODE_STALLED);
    assert!(text.contains("127.0.0.1"), "{text}");
    assert!(rx.try_recv().is_err(), "одно сообщение на серию отказов");
    assert_eq!(st.at_subscribe(&ctx, Ok(block())).await.unwrap(), block());
    st.at_subscribe(&ctx, Ok(block())).await.unwrap();
    let MarketEvent::Notice { code, .. } = rx.try_recv().unwrap() else { panic!("не Notice") };
    assert_eq!(code, CODE_RESUMED);
    assert!(rx.try_recv().is_err());
    // Журнал: «не ответил» и «снова идут» — по одной записи на переход, плюс одна «не ушло» (канала ещё не было).
    let j = said(&ctx).await;
    assert_eq!(j.len(), 3, "{j:?}");
    assert_eq!(j.iter().filter(|m| m.starts_with("Узел BSC: не ответил при подписке")).count(), 1, "{j:?}");
    assert_eq!(j.iter().filter(|m| m.starts_with("Узел BSC: блоки снова идут")).count(), 1, "{j:?}");
    assert_eq!(j.iter().filter(|m| m.contains("не ушло")).count(), 1, "{j:?}");
}

/// Критика хвостов (№167): узел завис после подписки (head_stall уже сообщил «блок не растёт»), пересборка подписки
/// упала на eth_blockNumber — второго dex.node_stalled нет.
#[tokio::test]
async fn no_second_stall_after_head_stall() {
    let ctx = ctx("after-stall").await;
    ctx.settings.set(SETTING, Scope::Global, Some(json!(60)), "тест").await.unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let st = Stall::default();
    st.set_out(tx);
    let head = arb::venues::bsc_dex::node::heads::Head {
        number: block(),
        received_at: chrono::Utc::now() - chrono::Duration::minutes(2),
    };
    st.step(&ctx, Some(head), None, None, None).await;
    let MarketEvent::Notice { code, .. } = rx.try_recv().unwrap() else { panic!("не Notice") };
    assert_eq!(code, CODE_STALLED);
    assert!(st.at_subscribe(&ctx, refused().await).await.is_err());
    assert!(rx.try_recv().is_err(), "второго «узел встал» нет");
}
