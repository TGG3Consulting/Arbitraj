//! Файл: tests/core_sold_safe_587.rs
//! Что делает: решение 587, вторые правки по критике — деньги не уходят дважды:
//! - строка хронологии закрытой сделки, записанная одновременно с отметкой перегона «вывод принят» и «вернулись», их не
//!   стирает: кнопки «Перегнать» не появляется;
//! - «чем найти» продажу с неизвестным исходом переживает отказ новой продажи до отправки, снимается её исполнением,
//!   заменяется новым неизвестным исходом;
//! - бот нашёл, что продал всё, а база не пишет: перегона нет, человек узнаёт об этом, в базе сделка прежняя;
//! - «бот ещё раз спросит» обещано, только если сроки risk.outcome_* заданы.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/sold_587_common, tests/replay_587_common.

mod replay_587_common;
mod sold_587_common;

use std::sync::Arc;

use arb::core::Core;
use arb::core::cash_accepted;
use arb::core::cash_return_parts::{get, put};
use arb::core::cash_return_state::{UsdtReturn, set};
use arb::core::credit_lock::selling;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::save;
use arb::core::manual_own::human_hold;
use arb::core::manual_own::late_sale::remember;
use arb::core::manual_own::sold_text::Ask;
use arb::core::op_error::OpError;
use arb::gateway::contract::VenueKind;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::settings::value::Scope;
use replay_587_common::orders::{cex, cex_unknown, dex, dex_coin, dex_unknown, request};
use replay_587_common::{Order, Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, start, start_with};
use sold_587_common::{d, deal, jct, pit, sold_manually, v, wait_deal};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn note_does_not_erase_accepted_transfer() {
    let (core, _) = start(&dir("s587note"), None).await;
    let (from, to, amount) = (v("bsc_dex"), v("mexc"), d("44.88"));
    for n in 0..150 {
        let id = format!("n{n}PIT");
        let mut x = pit(&id);
        (x.step, x.qty) = (Step::Closed, Decimal::ZERO);
        put(&mut x, UsdtReturn::Pending { amount, from: from.clone(), to: to.clone(), cur: None, no: None, unasked: false });
        save(&core, &x).await;
        let say = |t: &'static str| {
            let (c, id) = (core.clone(), id.clone());
            tokio::spawn(async move { human_hold::note(&c, &id, t).await })
        };
        let notes = [say("раз"), say("два"), say("три")];
        let (c, i, f) = (core.clone(), id.clone(), from.clone());
        let sent = tokio::spawn(async move { cash_accepted::mark(&c, &i, &f, d("44.88"), Default::default()).await });
        for t in notes {
            t.await.unwrap();
        }
        sent.await.unwrap();
        let y = deal(&core, &id);
        assert_eq!((y.usdt_accepted.len(), in_base(&core, &id).await.usdt_accepted.len()), (1, 1), "{id}: «вывод принят»");
        assert!(matches!(y.usdt_return, Some(UsdtReturn::Pending { .. })), "кнопки «Перегнать» нет");
        assert_eq!(y.timeline.len(), 3, "строки хронологии на месте");
    }
}

/// Сделка, какой её увидит перезапуск.
async fn in_base(core: &Core, id: &str) -> Deal {
    let all: Vec<Deal> = arb::core::persist::load(&core.inner.deps.db, "deal").await.unwrap();
    all.into_iter().find(|x| x.id == id).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_parts_do_not_erase_each_other() {
    // Две части возврата идут одновременно: вывод одной принят площадкой, другая в этот миг «не вернулась».
    let (core, _) = start(&dir("s587parts"), None).await;
    let (a, b, to) = (v("bsc_dex"), v("mexc"), v("bingx"));
    for n in 0..150 {
        let id = format!("p{n}JCT");
        let mut x = jct(&id);
        (x.step, x.qty) = (Step::Closed, Decimal::ZERO);
        for (from, sum) in [(&a, "335"), (&b, "136.96")] {
            put(&mut x, UsdtReturn::Pending { amount: d(sum), from: from.clone(), to: to.clone(), cur: None, no: None, unasked: false });
        }
        save(&core, &x).await;
        let (c, i, f) = (core.clone(), id.clone(), a.clone());
        let sent = tokio::spawn(async move { cash_accepted::mark(&c, &i, &f, d("335"), Default::default()).await });
        let (c, i, at) = (core.clone(), id.clone(), b.clone());
        let lost = UsdtReturn::NotReturned { amount: d("136.96"), at, result_at_failure: None, maybe_sent: None, why: "отказ".into(), cur: None, no: None };
        let other = tokio::spawn(async move { set(&c, &i, lost, "часть не вернулась").await });
        sent.await.unwrap();
        other.await.unwrap();
        for y in [deal(&core, &id), in_base(&core, &id).await] {
            assert_eq!(y.usdt_accepted.len(), 1, "{id}: «вывод принят» на месте");
            assert!(matches!(get(&y, Some(&a)), Some(UsdtReturn::Pending { .. })));
            assert!(matches!(get(&y, Some(&b)), Some(UsdtReturn::NotReturned { .. })));
        }
    }
}

/// Есть ли в учёте «чем найти» и какой ключ.
fn key(core: &Core, id: &str) -> Option<String> {
    deal(core, id).unsure_ask.map(|q| q.pending.key())
}

#[tokio::test]
async fn query_lives_until_new_sale_is_known() {
    let (core, _) = start(&dir("s587query"), None).await;
    let mut x = pit("q1PIT");
    (x.at, x.sale_unsure) = (v("mexc"), true);
    save(&core, &x).await;
    let req = request("q1PIT", &x.at, &dex_coin(), d("21943.3"));
    remember(&core, "q1PIT", &req, &cex_unknown(), false);
    assert_eq!(key(&core, "q1PIT").as_deref(), Some("s587"));
    // Отказ новой продажи до отправки: исход прежней всё ещё неизвестен — чем найти, на месте.
    let no = async { Err(OpError::from("не отправлено".to_string())) };
    assert!(selling(&core, &x, no).await.is_err());
    assert!(deal(&core, "q1PIT").sale_unsure);
    assert_eq!(key(&core, "q1PIT").as_deref(), Some("s587"));
    save(&core, &x).await;
    assert_eq!(key(&core, "q1PIT").as_deref(), Some("s587"));
    // Новая продажа тоже с неизвестным исходом — запись о ней; нечем искать или площадка не умеет — записи нет.
    remember(&core, "q1PIT", &req, &dex_unknown(), false);
    assert!(key(&core, "q1PIT").unwrap().starts_with("0x6fa1"));
    remember(&core, "q1PIT", &req, &cex_unknown(), true);
    assert_eq!(key(&core, "q1PIT"), None);
    remember(&core, "q1PIT", &req, &cex_unknown(), false);
    let bare = GatewayError::new(ErrorCode::OutcomeUnknown, None, "нет ответа");
    remember(&core, "q1PIT", &req, &bare, false);
    assert_eq!(key(&core, "q1PIT"), None);
    // Исполнена — искать нечего.
    remember(&core, "q1PIT", &req, &cex_unknown(), false);
    let done = cex(req, true).unwrap().unwrap();
    selling(&core, &x, async { Ok(done) }).await.unwrap();
    assert!(!deal(&core, "q1PIT").sale_unsure && key(&core, "q1PIT").is_none());
}

/// Остановленная сделка DEX с неизвестным исходом продажи 400 монет; `say` — ответ площадки.
async fn unsure(core: &Core, id: &str, say: Order) {
    let r = Replay::new("bsc_dex", VenueKind::Dex, Tape { coin: Some(Decimal::ZERO).into(), ..Default::default() });
    r.tape.orders.lock().unwrap().push_back(say);
    core.inner.deps.gw.register(Arc::new(r)).await;
    let mut x = pit(id);
    x.direction.asset = dex_coin();
    x.sells.clear();
    (x.proceeds, x.qty, x.sale_unsure) = (Decimal::ZERO, d("400"), true);
    save(core, &x).await;
    let req = request(id, &x.at, &x.direction.asset, x.qty);
    remember(core, id, &req, &dex_unknown(), false);
    save(core, &x).await;
}

#[tokio::test]
async fn found_whole_does_not_move_money_without_base() {
    let path = dir("s587base");
    let set = vec![
        ("risk.outcome_poll_s", Scope::Global, json!(5)),
        ("risk.outcome_max_s", Scope::Global, json!(5)),
    ];
    let (core, _) = start_with(&path, None, set).await;
    let say = dex(request("w1COIN", &v("bsc_dex"), &dex_coin(), d("400")), true).await;
    unsure(&core, "w1COIN", Order::says(say)).await;
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch(
        "CREATE TRIGGER stop_587 BEFORE INSERT ON core_state WHEN NEW.id = 'w1COIN' \
         BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END",
    )
    .unwrap();
    let t = sold_manually(&core, "w1COIN", "5").await.unwrap();
    assert!(t.contains("бот продал всё сам") && t.contains("база не приняла запись"), "{t}");
    let x = wait_deal(&core, "w1COIN", |x| matches!(x.usdt_return, Some(UsdtReturn::NotReturned { .. }))).await;
    let Some(UsdtReturn::NotReturned { why, .. }) = &x.usdt_return else { panic!("{:?}", x.usdt_return) };
    assert!(why.contains("база не приняла запись"), "перегон не начинался: {why}");
    // После перезапуска сделка прежняя: вопрос можно повторить, деньги никуда не уходили.
    let old = in_base(&core, "w1COIN").await;
    assert!(old.step == Step::Halted && old.unsure_ask.is_some() && old.sells.is_empty());
}

#[tokio::test]
async fn question_is_promised_only_with_terms() {
    let (core, _) = start(&dir("s587words"), None).await;
    unsure(&core, "t1COIN", Order::Silent).await;
    let ask = |core: &Core| Ask::of(core, &deal(core, "t1COIN")).button().input.unwrap();
    let t = ask(&core);
    assert!(t.contains("уже не узнает") && !t.contains("ещё раз спросит"), "{t}");
    for k in ["risk.outcome_poll_s", "risk.outcome_max_s"] {
        core.inner.deps.settings.set(k, Scope::Global, Some(json!(5)), "тест").await.unwrap();
    }
    assert!(ask(&core).contains("ещё раз спросит"));
    // Искать нечем (у площадки нет поиска ордера): не обещаем и говорим почему.
    let x = deal(&core, "t1COIN");
    let (req, e) = (request("t1COIN", &x.at, &dex_coin(), x.qty), dex_unknown());
    remember(&core, "t1COIN", &req, &e, true);
    let t = ask(&core);
    assert!(t.contains("нет поиска ордера") && !t.contains("ещё раз спросит"), "{t}");
}
