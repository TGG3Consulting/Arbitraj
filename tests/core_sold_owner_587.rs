//! Файл: tests/core_sold_owner_587.rs
//! Что делает: решение 587 — у сделки один хозяин: закрывает «Продано вручную» только тот, кто держит монету и снял её
//! запись. Каждая пара кнопок — в обоих порядках: «Продать сейчас», «Беру на себя», «Вернуть боту», второй ввод; монета
//! занята; записи «Ручного управления» после перезапуска. Живая сделка PIT (tests/sold_587_common).
//! Момент «другая кнопка ждёт сеть» задаётся её состоянием учёта: алерт (запись) снят, шаг прежний (manual.rs sell_now и
//! take_over до сети) — площадок в тесте нет, сеть не ждём.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/sold_587_common. Моков нет.

mod sold_587_common;

use arb::core::Core;
use arb::core::coin_key::CoinKey;
use arb::core::coin_ride::free_active;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::save;
use arb::core::manual::{load, persist, raise_alert, sell_now, take_over};
use arb::core::manual_halted::sell_halted;
use arb::core::manual_own::claim;
use arb::core::manual_own::load::{Fit, alert as fit_alert, holding as fit_holding};
use arb::core::manual_return::return_to_bot;
use arb::core::types::ManualAction;
use sold_587_common::base::{dir, entries, start};
use sold_587_common::{d, deal, pit, press, sold, sold_manually, wait_deal};

/// PIT со своей монетой (замок монеты у сделок теста — разный). Ошибок нет.
fn coin(id: &str) -> Deal {
    let mut x = pit(id);
    x.direction.asset.ticker = id.into();
    x
}

/// Сделка ждёт решения человека: алерт на экране. Возвращает id алерта.
async fn waiting(core: &Core, id: &str) -> String {
    raise_alert(core, coin(id), None, "убыток выше порога".into(), None).await;
    alert_id(core, id).unwrap()
}

/// id алерта сделки в памяти ядра.
fn alert_id(core: &Core, id: &str) -> Option<String> {
    let all = core.inner.alerts.lock().unwrap();
    all.values().find(|(a, _)| a.deal_id == id).map(|(a, _)| a.id.clone())
}

/// id записи «Беру на себя» сделки в памяти ядра.
fn holding_id(core: &Core, id: &str) -> Option<String> {
    let all = core.inner.holdings.lock().unwrap();
    all.values().find(|(h, _)| h.deal_id == id).map(|(h, _)| h.id.clone())
}

/// Сделка закрыта человеком ровно один раз: выручка = бот + ввод, шаг Closed.
fn closed_once(x: &Deal, got: &str) {
    assert_eq!((x.step, x.human_sales.len()), (Step::Closed, 1));
    assert_eq!(x.proceeds, sold(&pit("x")) + d(got));
}

#[tokio::test]
async fn sell_now_and_input() {
    let (core, j) = start(&dir("o587sell"), None).await;
    let a = waiting(&core, "a1PIT").await;
    // «Продать сейчас» ждёт сеть: алерт снят, шаг ещё «ждёт человека» — ввод отклонён, сделка не тронута.
    let row = core.inner.alerts.lock().unwrap().remove(&a).unwrap();
    let e = sold_manually(&core, "a1PIT", "0").await.unwrap_err();
    assert!(e.contains("другая кнопка"), "{e}");
    let x = deal(&core, "a1PIT");
    assert_eq!((x.step, x.human_sales.len(), x.qty), (Step::WaitingHuman, 0, pit("x").qty));
    // Продажа не удалась — алерт вернулся, ввод снова возможен; возврат начат один раз.
    core.inner.alerts.lock().unwrap().insert(a.clone(), row);
    sold_manually(&core, "a1PIT", "0").await.unwrap();
    // Обратный порядок: ввод уже закрыл сделку — «Продать сейчас» её не находит и закрытие не затирает.
    assert!(sell_now(&core, &a, false, None).await.unwrap_err().contains("нет"));
    closed_once(&deal(&core, "a1PIT"), "0");
    assert_eq!(entries(&j, "core.usdt_return", "a1PIT: возврат USDT").await.len(), 1);
    // Настоящее нажатие «Продать сейчас» без площадок: сбой, алерт на месте, ввод проходит.
    let b = waiting(&core, "a2PIT").await;
    assert!(sell_now(&core, &b, false, None).await.is_err());
    sold_manually(&core, "a2PIT", "0").await.unwrap();
    closed_once(&deal(&core, "a2PIT"), "0");
}

#[tokio::test]
async fn sell_halted_and_input() {
    let (core, _j) = start(&dir("o587halt"), None).await;
    // Остановленная: хозяин — сам шаг. «Продать сейчас» идёт (шаг «продажа») — ввод отклонён, сделка не тронута.
    let mut x = coin("g1PIT");
    x.step = Step::Selling;
    save(&core, &x).await;
    let e = sold_manually(&core, "g1PIT", "0").await.unwrap_err();
    assert!(e.contains("ведёт бот"), "{e}");
    assert!(deal(&core, "g1PIT").human_sales.is_empty());
    // Продажа не удалась (площадок нет) — снова остановлена, ввод проходит; после него продажа отказывает.
    x.step = Step::Halted;
    save(&core, &x).await;
    assert!(sell_halted(&core, "g1PIT", false, None).await.is_err());
    assert_eq!(deal(&core, "g1PIT").step, Step::Halted);
    sold_manually(&core, "g1PIT", "0").await.unwrap();
    assert!(sell_halted(&core, "g1PIT", false, None).await.unwrap_err().contains("не остановлена"));
    closed_once(&deal(&core, "g1PIT"), "0");
}

#[tokio::test]
async fn take_over_and_input() {
    let (core, _j) = start(&dir("o587take"), None).await;
    let a = waiting(&core, "b1PIT").await;
    sold_manually(&core, "b1PIT", "0").await.unwrap();
    assert!(take_over(&core, &a, "тест").await.is_err());
    closed_once(&deal(&core, "b1PIT"), "0");
    assert_eq!(holding_id(&core, "b1PIT"), None);
    // «Беру на себя» первым: шаг «Беру на себя» без записи (её ещё не поставили) — отказ; с записью — ввод проходит.
    let a = waiting(&core, "b2PIT").await;
    take_over(&core, &a, "тест").await.unwrap();
    let h = holding_id(&core, "b2PIT").unwrap();
    let row = core.inner.holdings.lock().unwrap().remove(&h).unwrap();
    assert!(sold_manually(&core, "b2PIT", "0").await.is_err());
    core.inner.holdings.lock().unwrap().insert(h, row);
    sold_manually(&core, "b2PIT", "0").await.unwrap();
    closed_once(&deal(&core, "b2PIT"), "0");
    assert_eq!(holding_id(&core, "b2PIT"), None);
}

#[tokio::test]
async fn return_to_bot_and_input() {
    let (core, _j) = start(&dir("o587back"), None).await;
    let a = waiting(&core, "c1PIT").await;
    take_over(&core, &a, "тест").await.unwrap();
    let h = holding_id(&core, "c1PIT").unwrap();
    // «Вернуть боту» без площадок не удаётся — запись остаётся у человека.
    assert!(return_to_bot(&core, &h).await.is_err());
    assert_eq!(holding_id(&core, "c1PIT"), Some(h.clone()));
    // «Вернуть боту» прошла: записи нет, шаг старой сделки «Беру на себя» — ввод её не закрывает.
    let (row, x) = claim::take_holding(&core, &h).unwrap();
    assert!(claim::take_holding(&core, &h).is_err(), "запись снимает один");
    let e = sold_manually(&core, "c1PIT", "5").await.unwrap_err();
    assert!(e.contains("возвращены боту"), "{e}");
    assert_eq!(deal(&core, "c1PIT").step, Step::TakenOver);
    // Обратный порядок: ввод первым — «Вернуть боту» записи не находит.
    claim::give_back(&core, row, x);
    sold_manually(&core, "c1PIT", "0").await.unwrap();
    assert!(return_to_bot(&core, &h).await.is_err());
    closed_once(&deal(&core, "c1PIT"), "0");
}

#[tokio::test]
async fn busy_coin_keeps_step_and_record() {
    let (core, _j) = start(&dir("o587busy"), None).await;
    for (id, took) in [("d1PIT", false), ("d2PIT", true)] {
        let a = waiting(&core, id).await;
        if took {
            take_over(&core, &a, "тест").await.unwrap();
        }
        let step = deal(&core, id).step;
        let key = CoinKey::of(coin(id).held_asset());
        assert!(arb::core::coin_ride::take(&core, &key));
        let t = sold_manually(&core, id, "0").await.unwrap();
        assert!(t.contains("жд"), "{t}");
        // Шаг и запись прежние — раньше шаг становился «остановлена», и на экране было две записи одной сделки.
        assert_eq!(deal(&core, id).step, step);
        assert_eq!(alert_id(&core, id).is_some(), !took);
        assert_eq!(holding_id(&core, id).is_some(), took);
        // Монета свободна — ожидание само повторяет ввод, один раз.
        free_active(&core, &key);
        let x = wait_deal(&core, id, |x| x.step == Step::Closed).await;
        closed_once(&x, "0");
    }
}

#[tokio::test]
async fn two_inputs_and_changed_amount() {
    let (core, _j) = start(&dir("o587two"), None).await;
    let a = waiting(&core, "e1PIT").await;
    let one = ManualAction::SoldManually { deal_id: "e1PIT".into(), usdt: "3".into(), at: Some(deal(&core, "e1PIT").at), cur: None };
    let (x, y) = tokio::join!(press(&core, one.clone()), press(&core, one));
    assert!(x.is_ok() || y.is_ok(), "{x:?} {y:?}");
    let z = wait_deal(&core, "e1PIT", |x| x.step == Step::Closed).await;
    closed_once(&z, "3");
    assert!(sold_manually(&core, "e1PIT", "3").await.is_err());
    assert_eq!(alert_id(&core, "e1PIT"), None, "{a}");
    // Количество изменилось между проверкой ввода и захватом — отказ, запись на месте.
    waiting(&core, "e2PIT").await;
    let e = claim::take(&core, "e2PIT", d("700"), claim::Asked::OwnSale).unwrap_err();
    assert!(e.contains("изменилось"), "{e}");
    assert_eq!(deal(&core, "e2PIT").step, Step::WaitingHuman);
    assert!(alert_id(&core, "e2PIT").is_some());
}

#[test]
fn records_from_base_by_step() {
    for step in [Step::Closed, Step::Halted] {
        assert_eq!(fit_alert(Some(step)), Fit::Skip);
    }
    assert_eq!(fit_alert(Some(Step::WaitingHuman)), Fit::Keep);
    assert_eq!(fit_alert(None), Fit::Keep);
    assert_eq!(fit_holding(Some(Step::Closed), false), Fit::Skip);
    assert_eq!(fit_holding(Some(Step::Halted), false), Fit::TakeOver);
    // Исход продажи ещё выясняется после перезапуска — шаг не трогаем.
    assert_eq!(fit_holding(Some(Step::Halted), true), Fit::Keep);
    assert_eq!(fit_holding(Some(Step::TakenOver), false), Fit::Keep);
}

#[tokio::test]
async fn restart_puts_records_in_order() {
    let (core, _j) = start(&dir("o587load"), None).await;
    for id in ["f1PIT", "f2PIT", "f3PIT", "f4PIT"] {
        waiting(&core, id).await;
    }
    let a = alert_id(&core, "f3PIT").unwrap();
    take_over(&core, &a, "тест").await.unwrap();
    persist(&core).await;
    // Падения между записями: f1 закрыта, а алерт в базе; f2 остановлена, а алерт в базе; f3 — след прежнего ожидания.
    for (id, step) in [("f1PIT", Step::Closed), ("f2PIT", Step::Halted), ("f3PIT", Step::Halted)] {
        let mut x = deal(&core, id);
        x.step = step;
        save(&core, &x).await;
    }
    // f5 — алерт в базу не попал: сделку не видно и закрыть нечем.
    let mut x = coin("f5PIT");
    x.step = Step::WaitingHuman;
    save(&core, &x).await;
    core.inner.alerts.lock().unwrap().clear();
    core.inner.holdings.lock().unwrap().clear();
    load(&core).await;
    assert_eq!((alert_id(&core, "f1PIT"), alert_id(&core, "f2PIT")), (None, None));
    assert_eq!(deal(&core, "f3PIT").step, Step::TakenOver);
    assert!(holding_id(&core, "f3PIT").is_some());
    assert!(alert_id(&core, "f4PIT").is_some());
    let y = deal(&core, "f5PIT");
    assert_eq!(y.step, Step::Halted);
    assert!(y.timeline.last().unwrap().1.contains("После перезапуска"));
    // Повторный ввод по закрытой до перезапуска сделке невозможен, по f5 — возможен.
    assert!(sold_manually(&core, "f1PIT", "44.88").await.is_err());
    sold_manually(&core, "f5PIT", "0").await.unwrap();
    closed_once(&deal(&core, "f5PIT"), "0");
}
