//! Файл: tests/core_sold_money_587.rs
//! Что делает: решение 587 — чужие деньги площадки не уходят вместе с вводом человека: неподтверждённый ввод ждёт кнопки и не
//! стоит в резерве; повтор — только если вся сумма была видна на счёте; «Перегнать» возвращает резерв; допуск — и на первой
//! попытке; «ушло» — по принятому выводу; без записи сделки в базу перевод не начинается. Числа PIT и JCT.
//! Баланс и отказ площадки в тесте не вызвать (реестр пуст), поэтому решения проверяются функциями human_hold.rs на учёте
//! ядра; сквозной путь через площадку — только чтением.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, rusqlite (триггер на настоящем файле учёта), tests/sold_587_common. Моков нет.

mod sold_587_common;

use std::path::Path;

use arb::core::Core;
use arb::core::cash_accepted::Accepted;
use arb::core::cash_return_hold::held;
use arb::core::cash_return_parts as parts;
use arb::core::cash_return_retry::fail;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::save;
use arb::core::manual::raise_alert;
use arb::core::manual_own::human_hold as hold;
use arb::core::manual_own::human_sale::{HumanSale, goes_itself, share};
use arb::core::op_error::OpError;
use arb::core::types::{ManualAction, StuckAlert};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, doge, entries, start, start_with};
use sold_587_common::{d, deal, jct, pit, press, sold, sold_manually, v, wait_deal};

/// Закрытая JCT: остаток продал человек на DEX за `got`, часть DEX — «идёт» на всю сумму. sure — ввод подтверждён.
fn closed(id: &str, got: &str, sure: bool) -> Deal {
    let mut x = jct(id);
    let (qty, amount) = (x.qty, d(got));
    x.human_sales.push(HumanSale {
        venue: v("bsc_dex"),
        qty,
        amount,
        share: share(&x, qty),
        hold: sure,
        seen: false, saved: false,
        by: "тест".into(),
        at: chrono::Utc::now(), cur: None });
    x.proceeds += amount;
    (x.qty, x.step) = (Decimal::ZERO, Step::Closed);
    let (from, to) = (v("bsc_dex"), v("bingx"));
    parts::put(&mut x, UsdtReturn::Pending { amount, from, to, cur: None, no: None, unasked: false });
    x
}

/// Резерв возвратов на DEX.
fn reserve(core: &Core) -> Decimal {
    held(core, &v("bsc_dex"), None, &arb::core::quote_unit::of(core, &v("bsc_dex"))).amount
}

/// Отказ площадки в выводе (деньги на месте).
fn refused() -> OpError {
    OpError::from(&GatewayError::new(ErrorCode::WithdrawLocked, Some(v("bsc_dex")), "удержание"))
}

#[test]
fn input_goes_itself_only_proven() {
    let x = pit("x");
    let s = share(&x, x.qty);
    assert!(s > Decimal::ZERO && s < d("0.0000002"), "{s}");
    assert!(goes_itself(false, Decimal::ZERO, s));
    assert!(!goes_itself(false, d("44.88"), s), "живая ошибка ввода PIT");
    assert!(goes_itself(true, d("342.29"), d("335.58")), "проверка по рынку прошла");
    assert_eq!(share(&x, Decimal::ZERO), Decimal::ZERO);
    let mut y = doge("y");
    (y.qty, y.sells) = (Decimal::ZERO, vec![]);
    assert_eq!(share(&y, y.qty), Decimal::ZERO);
}

#[tokio::test]
async fn pit_extra_digits_wait_for_button() {
    let (core, j) = start(&dir("m587pit"), None).await;
    save(&core, &pit("a1PIT")).await;
    let text = sold_manually(&core, "a1PIT", "44.88").await.unwrap();
    assert!(text.contains("ждут кнопки"), "{text}");
    assert!(entries(&j, "core.usdt_return", "a1PIT: возврат USDT").await.is_empty());
    // Резерв — только доля бота: завышенный ввод покупок площадки не держит.
    // Сложение и вычитание ввода у чисел в 28 знаков теряет последний знак — сверка до 12-го.
    assert_eq!(reserve(&core).round_dp(12), sold(&pit("x")).round_dp(12));
    // Причина и вопрос «Перегнать» называют ввод, вложенное и всю сумму (44.8595 + 44.88 = 89.74).
    let rec = core.manual_records().into_iter().find(|r| r.key == "u.a1PIT").unwrap();
    let ask = &rec.button("usdt_retry").unwrap().confirm;
    for t in [&rec.reason_full, ask] {
        assert!(t.contains("ввод 44.88 USDT") && t.contains("89.74 USDT"), "{t}");
        assert!(t.contains("чьи это деньги"), "{t}");
    }
    assert!(rec.button("usdt_retry").unwrap().disabled.is_none());
}

#[tokio::test]
async fn unseen_money_is_not_retried() {
    let (core, _j) = start(&dir("m587retry"), Some((3600, 5))).await;
    let (from, to) = (v("bsc_dex"), v("bingx"));
    let way = (&from, &to);
    // Денег на счёте не видно — «не вернулись» сразу, хотя повторы заданы; резерв ввода снят.
    save(&core, &closed("b1JCT", "342.29", true)).await;
    assert_eq!(reserve(&core), d("342.29"));
    let short = Err(OpError::from("свободно 100 — не хватает 242.29".to_string()));
    let e = hold::seen(&core, Some("b1JCT"), &from, d("342.29"), short).await.unwrap_err();
    assert!(!fail(&core, "b1JCT", d("342.29"), way, 0, &e).await);
    let x = deal(&core, "b1JCT");
    assert!(matches!(&x.usdt_return, Some(UsdtReturn::NotReturned { why, .. }) if why.contains("не видна")));
    assert!(!x.human_sales[0].hold);
    assert_eq!(reserve(&core), Decimal::ZERO);
    // До проверки баланса дело не дошло (сбой раньше) — тоже без повторов.
    save(&core, &closed("b2JCT", "342.29", true)).await;
    assert!(!fail(&core, "b2JCT", d("342.29"), way, 0, &OpError::from("сеть не прочитана".to_string())).await);
    // Деньги видели, площадка отказала в выводе — «ждёт повтора», резерв полный.
    save(&core, &closed("b3JCT", "342.29", true)).await;
    let ok = hold::seen(&core, Some("b3JCT"), &from, d("342.29"), Ok(d("342.29"))).await;
    assert_eq!(ok.unwrap(), d("342.29"));
    assert!(fail(&core, "b3JCT", d("342.29"), way, 0, &refused()).await);
    assert!(matches!(deal(&core, "b3JCT").usdt_return, Some(UsdtReturn::Retrying { .. })));
    assert_eq!(reserve(&core), d("342.29"));
    // Сделка без ввода человека повторяется, как раньше.
    let mut x = closed("b4JCT", "342.29", true);
    x.human_sales.clear();
    save(&core, &x).await;
    assert!(fail(&core, "b4JCT", d("342.29"), way, 0, &OpError::from("сеть не прочитана".to_string())).await);
}

#[tokio::test]
async fn press_takes_and_gives_back_reserve() {
    let (core, _j) = start(&dir("m587press"), None).await;
    let from = v("bsc_dex");
    save(&core, &closed("c1JCT", "342.29", false)).await;
    assert_eq!(reserve(&core), Decimal::ZERO);
    // «Перегнать»: сумма видна — на время вывода она в резерве; вывод отказан — резерв снова снят.
    let was = hold::begin(&core, "c1JCT", &from).await.unwrap();
    assert!(!was);
    hold::seen(&core, Some("c1JCT"), &from, d("342.29"), Ok(d("342.29"))).await.unwrap();
    assert_eq!(reserve(&core), d("342.29"));
    hold::end(&core, "c1JCT", &from, was, &refused());
    assert_eq!(reserve(&core), Decimal::ZERO);
    // Исход неизвестен: деньги могли уйти — резерв остаётся до решения человека.
    hold::seen(&core, Some("c1JCT"), &from, d("342.29"), Ok(d("342.29"))).await.unwrap();
    let mut e = refused();
    e.code = Some(ErrorCode::OutcomeUnknown);
    hold::end(&core, "c1JCT", &from, was, &e);
    assert_eq!(reserve(&core), d("342.29"));
}

#[tokio::test]
async fn tolerance_on_first_attempt_only_with_input() {
    let set = vec![("usdt.return_tolerance_usd", Scope::Venue("bsc_dex".into()), json!("0.5"))];
    let (core, _j) = start_with(&dir("m587tol"), None, set).await;
    let at = v("bsc_dex");
    save(&core, &closed("d1JCT", "342.29", true)).await;
    let t = hold::slack(&core, Some("d1JCT"), &at, d("342.29"));
    assert_eq!(t, d("0.5"));
    // Уменьшенная повтором сумма второй раз допуск не получает; у сделки без ввода его на первой попытке нет.
    assert_eq!(hold::slack(&core, Some("d1JCT"), &at, d("342.00")), Decimal::ZERO);
    let mut x = closed("d2JCT", "342.29", true);
    x.human_sales.clear();
    save(&core, &x).await;
    assert_eq!(hold::slack(&core, Some("d2JCT"), &at, d("342.29")), Decimal::ZERO);
    assert!(!hold::at(&core, Some("d2JCT"), &at) && hold::at(&core, Some("d1JCT"), &at));
    assert!(hold::enough(d("342.28"), d("342.29"), t));
    assert!(!hold::enough(d("341"), d("342.29"), t));
    assert!(!hold::enough(Decimal::ZERO, d("0.3"), t), "пустой счёт — не хватает");
    assert!(!hold::enough(d("342.28"), d("342.29"), Decimal::ZERO));
    // Ушло 342.28 вместо 342.29: строка в хронологии, «ушло» — по принятому площадкой выводу, 0.01 — не затрата.
    hold::seen(&core, Some("d1JCT"), &at, d("342.29"), Ok(d("342.28"))).await.unwrap();
    let mut y = deal(&core, "d1JCT");
    assert!(y.timeline.iter().any(|(_, t)| t.contains("342.28 вместо 342.29")));
    let (relay, part) = ("d1JCTu".to_string(), d("342.29"));
    y.usdt_accepted.push(Accepted { relay, from: at.clone(), qty: d("342.28"), part, clue: Default::default(), checking: false, cur: None, no: None });
    assert_eq!(hold::sent_fact(&y, "d1JCTu", &at), Some(d("342.28")));
    y.human_sales.clear();
    assert_eq!(hold::sent_fact(&y, "d1JCTu", &at), None, "без ввода — прежний расчёт");
}

#[tokio::test]
async fn restart_keeps_sum_and_never_sends_itself() {
    let path = dir("m587load");
    let (core, _j) = start(&path, Some((3600, 5))).await;
    // Перегон шёл, итога нет: после перезапуска — «не вернулись» на всю сумму (бот и человек), сам не повторяет.
    save(&core, &closed("g1JCT", "342.29", true)).await;
    // Ждал повтора: сумма и состояние сохранены.
    let mut x = closed("g2JCT", "335", true);
    let (amount, from, to) = (d("335"), v("bsc_dex"), v("bingx"));
    let why = "удержание".to_string();
    parts::put(&mut x, UsdtReturn::Retrying { amount, from: from.clone(), to, tries: 1, why, cur: None, no: None });
    hold::mark(&mut x, &from, true, None);
    save(&core, &x).await;
    core.inner.deals.lock().unwrap().clear();
    arb::core::ledger_load::load(&core).await;
    let y = deal(&core, "g1JCT");
    assert!(matches!(&y.usdt_return, Some(UsdtReturn::NotReturned { amount, why, .. })
        if *amount == d("342.29") && why.contains("перезапуск")));
    assert_eq!((y.step, y.human_sales.len()), (Step::Closed, 1));
    let z = deal(&core, "g2JCT");
    assert!(matches!(z.usdt_return, Some(UsdtReturn::Retrying { tries: 1, .. })));
    assert!(z.human_sales[0].hold && z.human_sales[0].seen);
    let cap = arb::core::cash_return_deal::own_cap(&core, &z, &from, amount);
    assert_eq!(cap, amount, "потолок повтора — бот и ввод");
}

/// Триггер на настоящем файле учёта: запись сделки `id` не проходит (on) или снова проходит.
fn block_writes(dir: &Path, id: &str, on: bool) {
    let c = rusqlite::Connection::open(dir.join("ledger.sqlite")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let sql = if on {
        format!(
            "CREATE TRIGGER stop_587 BEFORE INSERT ON core_state WHEN NEW.kind = 'deal' AND NEW.id = '{id}' \
             BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END"
        )
    } else {
        "DROP TRIGGER stop_587".to_string()
    };
    c.execute_batch(&sql).unwrap();
}

/// Причина «не вернулись» первой части.
fn why(x: &Deal) -> String {
    match &x.usdt_return {
        Some(UsdtReturn::NotReturned { why, .. }) => why.clone(),
        other => panic!("ждали «не вернулись», а {other:?}"),
    }
}

#[tokio::test]
async fn no_transfer_without_saved_deal() {
    let path = dir("m587db");
    let (core, _j) = start(&path, None).await;
    raise_alert(&core, pit("e1PIT"), None, "убыток".into(), None).await;
    block_writes(&path, "e1PIT", true);
    sold_manually(&core, "e1PIT", "0").await.unwrap();
    let x = deal(&core, "e1PIT");
    assert_eq!(x.step, Step::Closed);
    assert!(why(&x).contains("база не приняла запись"), "{}", why(&x));
    // Алерт в базе остался: после перезапуска сделка там ещё ждёт человека, и ввести сумму есть где.
    let db = &core.inner.deps.db;
    let kept: Vec<Vec<(StuckAlert, Deal)>> = arb::core::persist::load(db, "manual_alerts").await.unwrap();
    assert!(kept.iter().flatten().any(|(a, _)| a.deal_id == "e1PIT"));
    // «Перегнать» при том же сбое перевод тоже не начинает; база ожила — попытка идёт дальше.
    let again = ManualAction::UsdtRetry { deal_id: "e1PIT".into(), not_sent: None, small: false };
    press(&core, again.clone()).await.unwrap();
    let back = |x: &Deal| matches!(&x.usdt_return, Some(UsdtReturn::NotReturned { why, .. }) if why.starts_with("«Перегнать»"));
    let x = wait_deal(&core, "e1PIT", back).await;
    assert!(why(&x).contains("база не приняла запись"), "{}", why(&x));
    block_writes(&path, "e1PIT", false);
    press(&core, again).await.unwrap();
    let x = wait_deal(&core, "e1PIT", |x| back(x) && !why(x).contains("база не")).await;
    assert!(!why(&x).contains("база не"), "{}", why(&x));
}

#[tokio::test]
async fn auto_close_waits_for_base_too() {
    // Сделка без ввода человека при том же сбое базы — так же: перегон без записи не начинается, решает человек.
    let path = dir("m587auto");
    let (core, j) = start(&path, None).await;
    let mut x = pit("f1PIT");
    (x.qty, x.step) = (Decimal::ZERO, Step::Selling);
    save(&core, &x).await;
    block_writes(&path, "f1PIT", true);
    arb::core::ledger::finish(&core, &mut x, Step::Closed, "продано (выгодно)").await;
    let y = wait_deal(&core, "f1PIT", |y| matches!(y.usdt_return, Some(UsdtReturn::NotReturned { .. }))).await;
    assert_eq!(entries(&j, "core.usdt_return", "f1PIT: возврат USDT").await.len(), 1);
    assert!(why(&y).contains("база не приняла запись"), "{}", why(&y));
}
