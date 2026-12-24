//! Файл: tests/nocex_579_place.rs
//! Что делает: решение 579, этап 1 (проект рев.6, заметки судьи — nocex/design.md §1, §2, §5, §7) — Площадка DEX на
//! настоящем Parts (SQLite настроек и журнала — route_common::ctx) без узла, через настоящую подписку адаптера (Subs):
//! - Г1 / И4: attach без бирж → П, одна запись «запущена (бирж сети нет)»; повтор attach тем же каналом — те же задачи
//!   (id), записи нет; другим каналом — перезапуск (новые id, столько же задач), записи нет; detach → НЕТ, «остановлена»;
//! - И6 / Т1б (без бирж): выключенная площадка — ни задач, ни «запущена»; остановка рынка — без перехода;
//! - Т1в: у сети есть биржи — ЖДЁТ, задач нет, «не запущена» одна; ЖДЁТ —attach(cexless)→ П;
//! - Г7: передача подписке падает до узла (dex.chain не задана) — «возвращена», задачи П новые, их столько же;
//! - Н2: передача падает ПОСЛЕ pools/market.rs:46 (tokens.set): dex.chain = bsc, у сети BSC без профиля сбой
//!   eth_chainId не отказ (node/chain_id.rs:99-108), без bsc.node_http_rps узла нет (node/pace.rs:54-57); список [CAKE]
//!   без USDT → Err на market.rs:48 — Parts.tokens как до передачи, режим П, «возвращена».
//!
//! Ветка «после остановки подписки» на настоящем Parts — src/venues/bsc_dex/place_tests.rs. Ждёт записи п. 5б: Т1а
//! (голова по записи узла), Т2 полный П → Р → П (удачная рыночная подписка требует узла, market.rs:66).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx, CAKE), arb::venues::bsc_dex::{parts, resubscribe::{Subs, place}}.

mod route_common;

use serde_json::json;
use tokio::sync::mpsc;

use arb::core::types::Asset;
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::resubscribe::Subs;
use arb::venues::bsc_dex::resubscribe::place::{Mode, Note, State, text};

/// Настройка площадки bsc_dex. Паника — запись не прошла (это тест).
async fn set(p: &Parts, name: &str, v: serde_json::Value) {
    let s = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(name, s, Some(v), "тест").await.unwrap();
}

/// Сколько записей venue.heads с текстом `n` (повторы решения 155 — тоже записи). Ошибок нет.
async fn notes(p: &Parts, n: Note) -> usize {
    let all = p.ctx.journal.list(1000, None).await.unwrap();
    all.iter()
        .filter(|e| e.kind == "venue.heads" && e.message == text(n))
        .map(|e| e.repeats.unwrap_or(1) as usize)
        .sum()
}

/// Есть ли любая запись «Площадка: запущена». Ошибок нет.
async fn any_started(p: &Parts) -> bool {
    notes(p, Note::StartedNoCex).await + notes(p, Note::StartedAfterStop).await > 0
}

/// Живая площадка, подписка и канал ядра. Ошибок нет.
async fn live() -> (
    Parts,
    Subs,
    mpsc::Sender<MarketEvent>,
    mpsc::Receiver<MarketEvent>,
) {
    let p = Parts::new(route_common::ctx().await);
    set(&p, "venue.enabled", json!(true)).await;
    let (tx, rx) = mpsc::channel::<MarketEvent>(4096);
    (p, Subs::default(), tx, rx)
}

/// Монета CAKE записи route_common. Ошибок нет.
fn cake() -> Asset {
    Asset {
        chain: None,
        ticker: "CAKE".into(),
        contract: Some(route_common::CAKE),
    }
}

#[tokio::test]
async fn real_g1_attach_same_and_new_channel_detach() {
    let (p, subs, tx, _rx) = live().await;
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    let (st, n) = subs.place().snapshot();
    assert_eq!(st.mode, Mode::P);
    assert!(n > 0, "задачи Площадки идут");
    assert!(subs.place().is_p());
    let ids = subs.place().task_ids();
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    assert_eq!(
        subs.place().task_ids(),
        ids,
        "повтор attach тем же каналом — те же задачи"
    );
    let (tx2, _rx2) = mpsc::channel::<MarketEvent>(4096);
    subs.attach_place(&p, tx2, true).await.unwrap();
    let again = subs.place().task_ids();
    assert_eq!(again.len(), ids.len());
    assert!(
        again.iter().all(|i| !ids.contains(i)),
        "другой канал — задачи перезапущены"
    );
    assert_eq!(notes(&p, Note::StartedNoCex).await, 1);
    subs.detach_place(&p).await.unwrap();
    let off = State {
        mode: Mode::No,
        attached: false,
        cexless: true,
        told_wait: false,
    };
    assert_eq!(subs.place().snapshot(), (off, 0));
    assert_eq!(notes(&p, Note::Stopped).await, 1);
}

#[tokio::test]
async fn real_t1b_dex_off_no_tasks_no_started() {
    let (p, subs, tx, _rx) = live().await;
    set(&p, "venue.enabled", json!(false)).await;
    // Этап 2 (Н1): не жива — отказ ядру, «прикреплена» не запоминается (ядро повторит на пересборке).
    assert!(subs.attach_place(&p, tx.clone(), true).await.is_err());
    subs.subscribe(&p, vec![], tx.clone()).await.unwrap();
    subs.detach_place(&p).await.unwrap();
    assert_eq!(subs.place().snapshot().1, 0);
    assert_eq!(subs.place().mode(), Mode::No);
    assert!(!any_started(&p).await);
    assert_eq!(
        notes(&p, Note::NotStarted).await,
        0,
        "выключенная — без «у сети есть биржи»"
    );
}

#[tokio::test]
async fn real_t1v_with_cex_waits_then_cexless_starts() {
    let (p, subs, tx, _rx) = live().await;
    subs.attach_place(&p, tx.clone(), false).await.unwrap();
    subs.attach_place(&p, tx.clone(), false).await.unwrap();
    subs.subscribe(&p, vec![], tx.clone()).await.unwrap();
    assert_eq!(subs.place().mode(), Mode::Wait);
    assert_eq!(subs.place().snapshot().1, 0);
    assert_eq!(notes(&p, Note::NotStarted).await, 1);
    assert!(!any_started(&p).await);
    // ЖДЁТ —attach(cexless)→ П: биржи сети выключили до первой подписки.
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    assert_eq!(subs.place().mode(), Mode::P);
    assert!(subs.place().snapshot().1 > 0);
    assert_eq!(notes(&p, Note::StartedNoCex).await, 1);
}

#[tokio::test]
async fn real_g7_handover_failed_returns_place() {
    let (p, subs, tx, _rx) = live().await;
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    let ids = subs.place().task_ids();
    assert!(subs.subscribe(&p, vec![cake()], tx.clone()).await.is_err());
    assert_eq!(subs.place().mode(), Mode::P);
    let again = subs.place().task_ids();
    assert_eq!(again.len(), ids.len(), "задачи П снова, без утечки");
    assert!(
        again.iter().all(|i| !ids.contains(i)),
        "прежние задачи сняты"
    );
    assert_eq!(notes(&p, Note::Returned).await, 1);
    assert_eq!(notes(&p, Note::Handed).await, 0);
}

/// П-Н1 (решение 616): два раза в одном процессе — предупреждение «сеть узла не сверена» помнит окружение площадки, а не
/// процесс, и второй раз запись есть.
#[tokio::test]
async fn real_n2_tokens_restored_after_market_set() {
    n2().await;
    n2().await;
}

/// Н2: ошибка подписки после сверки сети — Parts.tokens прежние, режим П. Ошибок нет (паника теста).
async fn n2() {
    let (p, subs, tx, _rx) = live().await;
    set(&p, "dex.chain", json!("bsc")).await;
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    let before = p.tokens.all();
    let e = subs
        .subscribe(&p, vec![cake()], tx.clone())
        .await
        .unwrap_err();
    println!("ошибка передачи: {}", e.message);
    assert!(
        !e.message.contains("dex.chain"),
        "ошибка после проверки сети: {}",
        e.message
    );
    // Проверка сети пройдена (запись «сеть узла не сверена», node/chain_id.rs) — ошибка дальше, в market::subscribe.
    let all = p.ctx.journal.list(1000, None).await.unwrap();
    assert!(all.iter().any(|x| x.kind == "venue.chain_check"));
    assert_eq!(
        p.tokens.all(),
        before,
        "Parts.tokens — как до передачи (Н2)"
    );
    assert_eq!(subs.place().mode(), Mode::P);
    assert!(subs.place().snapshot().1 > 0);
    assert_eq!(notes(&p, Note::Returned).await, 1);
}
