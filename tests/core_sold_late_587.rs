//! Файл: tests/core_sold_late_587.rs
//! Что делает: решение 587 (критика реализации, В2, вариант А) — «Продано вручную» у сделки, чья продажа ботом кончилась
//! «исход неизвестен»: бот один раз спрашивает площадку. По одной бирже и одной DEX, ответы — из записей
//! (tests/replay_587_common/orders.rs): найдена полностью, частично, отклонена, не найдена, нет ответа; запись о продаже в
//! базе вместе с отметкой; подписи в записи нет; второй ввод и брошенный запрос.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/sold_587_common, tests/replay_587_common.

mod replay_587_common;
mod sold_587_common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::save;
use arb::core::manual_own::late_sale::secret;
use arb::core::manual_own::sold_text::Ask;
use arb::core::{outcome_resolve, persist};
use arb::gateway::contract::{Venue, VenueKind};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::settings::value::Scope;
use replay_587_common::orders::{cex, cex_unknown, dex, dex_coin, dex_unknown, request};
use replay_587_common::{Order, Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, start_with};
use sold_587_common::{d, deal, jct, pit, sold_manually, v, wait_deal};

const ID: &str = "lateDEAL";
const UNSURE: &str = "ещё не выяснен, в ваш итог не входит";

/// Сделка с неизвестным исходом продажи `qty` монет: на DEX (PIT) или на бирже mexc (JCT, продажа 21943.3 ещё не в учёте).
fn halted(on_dex: bool, qty: &str) -> Deal {
    let mut x = if on_dex { pit(ID) } else { jct(ID) };
    if on_dex {
        x.direction.asset = dex_coin();
    } else {
        (x.at, x.dex_account) = (v("mexc"), None);
    }
    x.sells.clear();
    (x.proceeds, x.qty) = (Decimal::ZERO, d(qty));
    x
}

/// Ядро, площадка с ответом и сделка: продажа прошла тем же путём, что у бота, — выяснение не удалось, отметка записана.
async fn stand(name: &str, on_dex: bool, qty: &str, say: Order) -> (Core, Replay) {
    let set = vec![
        ("risk.outcome_poll_s", Scope::Global, json!(1)),
        ("risk.outcome_max_s", Scope::Global, json!(2)),
    ];
    let (core, _) = start_with(&dir(name), None, set).await;
    let (id, kind) = if on_dex { ("bsc_dex", VenueKind::Dex) } else { ("mexc", VenueKind::Cex) };
    let r = Replay::new(id, kind, Tape { coin: Some(Decimal::ZERO).into(), ..Default::default() });
    r.tape.orders.lock().unwrap().push_back(say);
    core.inner.deps.gw.register(Arc::new(r.clone())).await;
    *core.inner.kinds.write().unwrap() = vec![(v(id), kind)];
    let mut x = halted(on_dex, qty);
    save(&core, &x).await;
    let e = if on_dex { dex_unknown() } else { cex_unknown() };
    let gw: Arc<dyn Venue> = Arc::new(r.clone());
    let req = request(ID, &x.at, &x.direction.asset, x.qty);
    assert!(outcome_resolve::trade(&core, "Ордер", ID, &x.at, &gw, &req, &e).await.is_none());
    x.sale_unsure = true;
    save(&core, &x).await;
    // Одной записью: в базе и отметка, и чем найти.
    let kept = in_base(&core).await;
    assert!(kept.sale_unsure && kept.unsure_ask.is_some());
    assert_eq!(r.asked(), 0);
    (core, r)
}

/// Сделка, какой её увидит перезапуск.
async fn in_base(core: &Core) -> Deal {
    let all: Vec<Deal> = persist::load(&core.inner.deps.db, "deal").await.unwrap();
    all.into_iter().find(|x| x.id == ID).unwrap()
}

/// Найденная продажа записана, ввода нет, вопрос снят — и в памяти, и в базе.
async fn once(core: &Core, got: &str) {
    for x in [deal(core, ID), in_base(core).await] {
        assert_eq!((x.sells.len(), x.human_sales.len()), (1, 0));
        assert_eq!(x.proceeds, d(got));
        assert!(!x.sale_unsure && x.unsure_ask.is_none());
    }
}

#[tokio::test]
async fn found_whole_closes_without_input() {
    let say = dex(request(ID, &v("bsc_dex"), &dex_coin(), d("400")), true).await;
    let (core, r) = stand("l587wholedex", true, "400", Order::says(say)).await;
    let t = sold_manually(&core, ID, "5").await.unwrap();
    assert!(t.contains("бот продал всё сам") && t.contains("ввод не нужен"), "{t}");
    assert_eq!((deal(&core, ID).step, r.asked()), (Step::Closed, 1));
    assert!(sold_manually(&core, ID, "5").await.is_err());
    once(&core, "12").await;
    let say = cex(request(ID, &v("mexc"), &dex_coin(), d("21943.3")), true);
    let (core, _) = stand("l587wholecex", false, "21943.3", Order::says(say)).await;
    sold_manually(&core, ID, "5").await.unwrap();
    assert_eq!(deal(&core, ID).step, Step::Closed);
    once(&core, "137.1017384").await;
}

#[tokio::test]
async fn found_part_asks_input_again() {
    for on_dex in [true, false] {
        let (say, sum, got, left) = if on_dex {
            (dex(request(ID, &v("bsc_dex"), &dex_coin(), d("729")), true).await, "729", "12", "329")
        } else {
            (cex(request(ID, &v("mexc"), &dex_coin(), d("76727.1")), true), "76727.1", "137.1017384", "54783.8")
        };
        let (core, r) = stand(&format!("l587part{on_dex}"), on_dex, sum, Order::says(say)).await;
        let e = sold_manually(&core, ID, "5").await.unwrap_err();
        assert!(e.contains(&format!("Ваш остаток {left}")) && e.contains("введите сумму снова"), "{e}");
        let x = deal(&core, ID);
        assert_eq!((x.step, x.qty), (Step::Halted, d(left)));
        once(&core, got).await;
        // Второй раз площадку не спрашивают; ввод — за остаток.
        let t = sold_manually(&core, ID, "5").await.unwrap();
        assert!(!t.contains(UNSURE), "{t}");
        let x = deal(&core, ID);
        assert_eq!((x.step, x.sells.len(), r.asked()), (Step::Closed, 1, 1));
        assert_eq!((x.human_sales[0].qty, x.proceeds), (d(left), d(got) + d("5")));
    }
}

#[tokio::test]
async fn refused_clears_mark_and_input_goes_on() {
    for on_dex in [true, false] {
        let say = if on_dex {
            dex(request(ID, &v("bsc_dex"), &dex_coin(), d("400")), false).await
        } else {
            cex(request(ID, &v("mexc"), &dex_coin(), d("21943.3")), false)
        };
        let (core, r) = stand(&format!("l587no{on_dex}"), on_dex, "400", Order::says(say)).await;
        let t = sold_manually(&core, ID, "5").await.unwrap();
        assert!(!t.contains(UNSURE), "{t}");
        let x = deal(&core, ID);
        assert_eq!((x.step, x.sells.len(), x.proceeds, r.asked()), (Step::Closed, 0, d("5"), 1));
        assert!(x.timeline.iter().any(|(_, t)| t.contains("продажа бота не исполнилась")));
    }
}

#[tokio::test]
async fn unknown_closes_with_words() {
    let later = GatewayError::new(ErrorCode::OutcomeUnknown, None, "квитанция не разобрана");
    let cannot = GatewayError::new(ErrorCode::NotApplicable, None, "не умеет");
    let says = [(true, Ok(None)), (false, Ok(None)), (true, Err(later)), (false, Err(cannot))];
    for (n, (on_dex, say)) in says.into_iter().enumerate() {
        let (core, r) = stand(&format!("l587none{n}"), on_dex, "400", Order::says(say)).await;
        let b = Ask::of(&core, &deal(&core, ID)).button();
        assert!(b.input.unwrap().contains(UNSURE) && b.confirm.contains(UNSURE));
        let t = sold_manually(&core, ID, "5").await.unwrap();
        assert!(t.contains(UNSURE) && t.contains("бот этого больше не отследит"), "{t}");
        let x = deal(&core, ID);
        assert_eq!((x.step, x.proceeds, r.asked()), (Step::Closed, d("5"), 1));
        assert!(x.timeline.iter().any(|(_, t)| t.starts_with("Продано вручную") && t.contains(UNSURE)));
        assert!(!x.sale_unsure && x.unsure_ask.is_none());
    }
}

#[tokio::test]
async fn silence_is_limited_and_second_input_refused() {
    for on_dex in [true, false] {
        let (core, r) = stand(&format!("l587mute{on_dex}"), on_dex, "400", Order::Silent).await;
        let t = Instant::now();
        let c = core.clone();
        let first = tokio::spawn(async move { sold_manually(&c, ID, "5").await });
        wait_deal(&core, ID, |x| x.step == Step::Selling).await;
        assert!(sold_manually(&core, ID, "7").await.is_err());
        let text = first.await.unwrap().unwrap();
        assert!(text.contains(UNSURE), "{text}");
        assert!(t.elapsed() < Duration::from_secs(5), "вопрос — не дольше risk.outcome_poll_s");
        let x = deal(&core, ID);
        assert_eq!((x.step, x.human_sales.len(), x.proceeds, r.asked()), (Step::Closed, 1, d("5"), 1));
    }
}

#[tokio::test]
async fn dropped_request_leaves_deal_as_it_was() {
    let (core, _) = stand("l587drop", true, "400", Order::Silent).await;
    let c = core.clone();
    // Мимо Core::command: тот сам уводит команду в отдельную задачу, и обрыв запроса экрана её не прерывает.
    let job = tokio::spawn(async move { arb::core::manual_halted::sold_manually(&c, ID, ("5", None), Some(&deal(&c, ID).at), "тест").await });
    wait_deal(&core, ID, |x| x.step == Step::Selling).await;
    job.abort();
    let x = wait_deal(&core, ID, |x| x.step == Step::Halted).await;
    assert!(x.step == Step::Halted && x.sale_unsure && x.unsure_ask.is_some(), "{:?}", x.timeline);
    assert!(core.inner.active.lock().unwrap().is_empty(), "монета свободна");
}

#[test]
fn signatures_are_not_kept() {
    let hash = format!("0x{}", "ab".repeat(32));
    assert!(!secret(&json!({"venue_ref": hash, "nonce": 41, "sig": null})));
    assert!(secret(&json!({"parse": {"rfq": {"signature": "0x01"}}})));
    assert!(secret(&json!([{"offer": format!("0x{}", "ab".repeat(65))}])));
    assert!(secret(&json!({"raw": vec![7; 65]})));
}
