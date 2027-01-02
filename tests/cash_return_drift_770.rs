//! Файл: tests/cash_return_drift_770.rs
//! Что проверяет: решение 770 (критик П2.1, М5; критик П2.2, О1, М3) — возврат выручки уходит только в той валюте, в которой она получена.
//! Основную валюту биржи меняли и до отметки venue.quote_base_fixed, и мимо неё (откат на прежнюю сборку):
//! - часть без подписи с выручкой в валюте отметки стоит с причиной, повторы целы; настройку исправили — идёт сама, и после перезапуска;
//! - часть без подписи с выручкой в другой валюте или неясно в какой — «не вернулись», сама не уходит и после исправления;
//! - новая часть при заданном списке подписана валютой продажи и подпись не теряет; «Перегнать» другую валюту не отправляет;
//! - валюта менялась туда и обратно, у сделок группы она разная или история не прочитана — «не вернулись», решает человек;
//! - часть, найденная при запуске, тоже подписана; без списка валют история не читается вовсе;
//! - причина называет биржу, обе валюты и что делать; пока часть ждала, её закрыл человек — запись остаётся его.
//!
//! Проверка механизма, не запись: ядро на настоящей SQLite без площадок в реестре — попытка перегона кончается до вывода.
//! Куски общего возврата группы — tests/core_piece_drift_770.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/sold_587_common.
mod sold_587_common;

use std::time::Duration;

use arb::core::Core;
use arb::core::cash_return_hold::held;
use arb::core::cash_return_parts::{Spot, put};
use arb::core::cash_return_retry::resume;
use arb::core::cash_return_state::{UsdtReturn, set};
use arb::core::coin_group::hold_parts;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::{DealGroup, GroupSum};
use arb::core::ledger::{finish, save};
use arb::core::manual_own::human_hold as hold;
use arb::core::manual_own::human_sale::HumanSale;
use arb::core::proceeds_ledger::add;
use arb::core::types::{Cash, ManualAction as A};
use arb::settings::scope::Scope;
use arb::settings::venue_quotes::{FIXED, KEY};
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, doge, start, wait_state};
use sold_587_common::{press, sell, v};

const STANDS: &str = "основная валюта (venue.quote_asset) — USDT, а старые записи биржи — в USDC. Верните USDC";
const ATTEMPT: &str = "Возврат USDT: попытка 1 из 1";
const HAND: &str = "отметьте «Перегнано вручную»";

/// Основная валюта биржи — записью человека, как в истории настроек.
async fn quote(core: &Core, venue: &str, ticker: &str) {
    core.inner.deps.settings.set(KEY, Scope::Venue(venue.into()), Some(json!(ticker)), "тест").await.unwrap();
}

/// Отметка основной валюты биржи: новая сборка поставила её при первой записи списка, прежняя её не знает.
fn mark(core: &Core, venue: &str, ticker: &'static str) {
    core.inner.deps.settings.mark_now(FIXED, Scope::Venue(venue.into()), move |_| Some(json!(ticker)), "тест").unwrap();
}

/// Куплено на bingx, бот только что продал на mexc на 300 без подписи валюты.
fn sold(id: &str) -> Deal {
    let mut x = doge(id);
    x.sells = vec![sell("mexc", "3000", "0.1", ("DOGE", "0"))];
    x.proceeds = Decimal::from(300);
    x
}

/// Закрытая сделка с частью «ждёт повтора» в учёте; `cur` — подпись валюты.
fn waiting(core: &Core, mut x: Deal, cur: Option<&str>) {
    x.step = Step::Closed;
    x.usdt_return = Some(UsdtReturn::Retrying {
        amount: Decimal::from(300),
        from: v("mexc"),
        to: v("bingx"),
        tries: 0,
        why: "сбой".into(),
        cur: cur.map(str::to_string),
        no: None,
    });
    core.inner.deals.lock().unwrap().insert(x.id.clone(), x);
}

fn lines(core: &Core, id: &str) -> Vec<String> {
    core.deals().into_iter().find(|d| d.id == id).unwrap().timeline.into_iter().map(|(_, t)| t).collect()
}

fn tried(core: &Core, id: &str) -> bool {
    lines(core, id).iter().any(|l| l.starts_with(ATTEMPT))
}

fn gone(s: &UsdtReturn) -> bool {
    matches!(s, UsdtReturn::NotReturned { .. })
}

fn stands(s: &UsdtReturn) -> bool {
    matches!(s, UsdtReturn::Retrying { tries: 0, why, .. } if why.contains(STANDS))
}

/// Таблица истории настроек на месте (true) или её не прочитать.
fn history(path: &std::path::Path, there: bool) {
    let c = rusqlite::Connection::open(path.join("t.sqlite")).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    let (a, b) = if there { ("hidden_770", "settings_history") } else { ("settings_history", "hidden_770") };
    c.execute_batch(&format!("ALTER TABLE {a} RENAME TO {b}")).unwrap();
}

/// Ждёт состояние части и возвращает его; не дождались — тест падает с хронологией.
async fn until(core: &Core, id: &str, ok: impl Fn(&UsdtReturn) -> bool) -> UsdtReturn {
    let s = wait_state(core, id, Duration::from_secs(30), &ok).await;
    assert!(s.as_ref().is_some_and(&ok), "{id}: {s:?} {:#?}", lines(core, id));
    s.unwrap()
}

/// «Не вернулись» с этими словами в причине.
fn lost(s: &UsdtReturn, words: &[&str]) {
    let UsdtReturn::NotReturned { why, .. } = s else { panic!("{s:?}") };
    assert!(words.iter().all(|w| why.contains(w)), "{why}");
}

/// Выручка в валюте отметки, расхождение у биржи выручки или у биржи покупки: стоит, повторы целы, после исправления идёт сама.
#[tokio::test]
async fn unsigned_part_waits_and_continues() {
    for (venue, id) in [("mexc", "q1DOGE"), ("bingx", "q2DOGE")] {
        let (core, _j) = start(&dir(&format!("770-drift-{venue}")), Some((1, 1))).await;
        quote(&core, venue, "USDC").await;
        waiting(&core, sold(id), None);
        tokio::time::sleep(Duration::from_millis(20)).await;
        quote(&core, venue, "USDT").await;
        mark(&core, venue, "USDC");
        resume(&core);
        let UsdtReturn::Retrying { why, .. } = until(&core, id, stands).await else { panic!() };
        assert!(why.starts_with(&format!("{venue}: ")), "{why}");
        // Две паузы повтора: ни одной попытки.
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(!tried(&core, id), "{:#?}", lines(&core, id));
        until(&core, id, stands).await;
        quote(&core, venue, "USDC").await;
        until(&core, id, gone).await;
        assert!(tried(&core, id), "{:#?}", lines(&core, id));
    }
}

/// Пример критика: отметка USDC, откат, основная — USDT, продажа на 300 USDT без подписи, настройку вернули — 300 USDC не уходят. То же,
/// если валюта менялась за время сделки.
#[tokio::test]
async fn part_sold_in_other_currency_never_goes() {
    for (restored, id) in [(true, "q3DOGE"), (false, "q4DOGE")] {
        let (core, _j) = start(&dir(&format!("770-drift-other-{restored}")), Some((1, 1))).await;
        mark(&core, "mexc", "USDC");
        waiting(&core, sold(id), None);
        tokio::time::sleep(Duration::from_millis(20)).await;
        if restored {
            quote(&core, "mexc", "USDC").await;
        }
        resume(&core);
        let s = until(&core, id, gone).await;
        lost(&s, &["mexc: выручка получена в USDT", "старые записи биржи — в USDC", "переведите USDT сами и", HAND]);
        assert_eq!(s.cur(), Some("USDT"), "валюта названа и в записи");
        if restored {
            let e = press(&core, A::UsdtRetry { deal_id: id.into(), not_sent: None, small: false }).await.unwrap_err();
            assert!(e.contains("mexc: выручка получена в USDT") && e.contains("— USDC"), "{e}");
        }
        assert!(!tried(&core, id));
        until(&core, id, gone).await;
    }
    let (core, _j) = start(&dir("770-drift-unclear"), Some((1, 1))).await;
    let mut x = sold("q5DOGE");
    tokio::time::sleep(Duration::from_millis(20)).await;
    quote(&core, "mexc", "USDC").await;
    mark(&core, "mexc", "USDC");
    x.sells[0].finished_at = chrono::Utc::now();
    waiting(&core, x, None);
    resume(&core);
    lost(&until(&core, "q5DOGE", gone).await, &["mexc: ", "неясно", "USDC, USDT", HAND]);
    let e = press(&core, A::UsdtRetry { deal_id: "q5DOGE".into(), not_sent: None, small: false }).await.unwrap_err();
    assert!(e.contains("неясно"), "{e}");
    assert!(!tried(&core, "q5DOGE"));
}

/// Новая часть подписана сразу: продажа при расхождении — в USDT, и уходит, пока основная USDT; вернули USDC — «Перегнать» отказывает.
#[tokio::test]
async fn new_part_is_signed_with_currency_of_sale() {
    let (core, _j) = start(&dir("770-drift-new"), Some((1, 1))).await;
    mark(&core, "mexc", "USDC");
    finish(&core, &mut sold("q6DOGE"), Step::Closed, "продано (выгодно)").await;
    let s = until(&core, "q6DOGE", gone).await;
    assert!(tried(&core, "q6DOGE"), "{:#?}", lines(&core, "q6DOGE"));
    assert_eq!(s.cur(), Some("USDT"), "подпись пережила сбой, захват и повтор");
    quote(&core, "mexc", "USDC").await;
    let e = press(&core, A::UsdtRetry { deal_id: "q6DOGE".into(), not_sent: None, small: false }).await.unwrap_err();
    assert!(e.contains("mexc: выручка получена в USDT, а основная валюта биржи (venue.quote_asset) — USDC"), "{e}");
    // Валюта менялась между началом сделки и продажей — перегон не начинается.
    let mut x = sold("q7DOGE");
    x.started_at -= chrono::Duration::seconds(60);
    finish(&core, &mut x, Step::Closed, "продано (выгодно)").await;
    lost(&until(&core, "q7DOGE", gone).await, &["mexc: ", "неясно", HAND]);
    assert!(!tried(&core, "q7DOGE"));
    // Списка не было — запись как раньше, без подписи, и история настроек не читается: её здесь и нет.
    let path = dir("770-drift-none");
    let (core, _j) = start(&path, Some((1, 1))).await;
    history(&path, false);
    finish(&core, &mut sold("q8DOGE"), Step::Closed, "продано (выгодно)").await;
    let s = until(&core, "q8DOGE", gone).await;
    let UsdtReturn::NotReturned { why, cur: None, .. } = &s else { panic!("{s:?}") };
    assert!(tried(&core, "q8DOGE") && !why.contains("история"), "{why}");
}

/// После перезапуска: часть с подписью валюты отметки ждёт исправления и идёт, с подписью нынешней основной — идёт сразу.
#[tokio::test]
async fn signed_parts_after_restart() {
    let (core, _j) = start(&dir("770-drift-restart"), Some((1, 1))).await;
    mark(&core, "mexc", "USDC");
    waiting(&core, sold("q9DOGE"), Some("USDC"));
    waiting(&core, sold("r1DOGE"), Some("USDT"));
    resume(&core);
    until(&core, "r1DOGE", gone).await;
    assert!(tried(&core, "r1DOGE"));
    until(&core, "q9DOGE", stands).await;
    quote(&core, "mexc", "USDC").await;
    assert_eq!(until(&core, "q9DOGE", gone).await.cur(), Some("USDC"));
    assert!(tried(&core, "q9DOGE"));
}

/// М3: пока часть ждала исправления, человек отметил «Перегнано вручную» — после исправления запись не меняется и попытки нет.
#[tokio::test]
async fn part_closed_by_human_while_waiting_stays_closed() {
    let (core, _j) = start(&dir("770-drift-closed"), Some((1, 1))).await;
    mark(&core, "mexc", "USDC");
    waiting(&core, sold("r2DOGE"), Some("USDC"));
    resume(&core);
    until(&core, "r2DOGE", stands).await;
    let manual = UsdtReturn::Manual {
        amount: Decimal::from(300),
        at: v("mexc"),
        to: v("bingx"),
        by: "тест".into(),
        credited: None,
        cur: None,
        no: None,
    };
    set(&core, "r2DOGE", manual, "").await;
    quote(&core, "mexc", "USDC").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let s = until(&core, "r2DOGE", |s| matches!(s, UsdtReturn::Manual { .. })).await;
    assert_eq!(s.cur(), Some("USDC"));
    assert!(!tried(&core, "r2DOGE"));
}

/// Валюта менялась туда и обратно за время сделки; у двух сделок общего возврата группы она разная — решает человек.
#[tokio::test]
async fn currency_changed_twice_or_differs_in_group_is_for_human() {
    let (core, _j) = start(&dir("770-drift-twice"), Some((1, 1))).await;
    let mut x = sold("r4DOGE");
    for t in ["USDC", "USDT"] {
        tokio::time::sleep(Duration::from_millis(20)).await;
        quote(&core, "mexc", t).await;
    }
    mark(&core, "mexc", "USDT");
    tokio::time::sleep(Duration::from_millis(20)).await;
    x.sells[0].finished_at = chrono::Utc::now();
    waiting(&core, x, None);
    // Носитель продал в USDT, вложенная — в USDC своей парой.
    let (mut lead, mut other) = (sold("r5DOGE"), sold("r6DOGE"));
    other.sells[0].request.cash = arb::core::types::Cash::Named("USDC".into());
    other.step = Step::Closed;
    core.inner.deals.lock().unwrap().insert("r6DOGE".into(), other);
    let mut g = DealGroup::new("r5DOGE");
    g.sum = Some(GroupSum { deals: vec!["r6DOGE".into()], others: Decimal::ZERO, usdt: Decimal::from(300), cur: None });
    lead.group = Some(Box::new(g));
    waiting(&core, lead, None);
    resume(&core);
    for id in ["r4DOGE", "r5DOGE"] {
        lost(&until(&core, id, gone).await, &["mexc: ", "неясно", "USDC, USDT", HAND]);
        assert!(!tried(&core, id));
    }
}

/// История настройки не прочитана — «не вернулись» с этой причиной; прочиталась — «Перегнать» отправляет.
#[tokio::test]
async fn unread_history_is_for_human() {
    let path = dir("770-drift-history");
    let (core, _j) = start(&path, Some((1, 1))).await;
    mark(&core, "mexc", "USDT");
    tokio::time::sleep(Duration::from_millis(300)).await;
    history(&path, false);
    waiting(&core, sold("r7DOGE"), None);
    resume(&core);
    lost(&until(&core, "r7DOGE", gone).await, &["mexc: ", "история настройки venue.quote_asset не прочитана", HAND]);
    let retry = || A::UsdtRetry { deal_id: "r7DOGE".into(), not_sent: None, small: false };
    assert!(press(&core, retry()).await.unwrap_err().contains("не прочитана"));
    assert!(!tried(&core, "r7DOGE"));
    history(&path, true);
    press(&core, retry()).await.unwrap();
}

/// М1: у части с подписью расхождение у биржи покупки — ждёт исправления, повторы целы, потом идёт сама.
#[tokio::test]
async fn signed_part_waits_for_buying_venue() {
    let (core, _j) = start(&dir("770-drift-to"), Some((1, 1))).await;
    mark(&core, "bingx", "USDC");
    waiting(&core, sold("r8DOGE"), Some("USDT"));
    resume(&core);
    let UsdtReturn::Retrying { why, .. } = until(&core, "r8DOGE", stands).await else { panic!() };
    assert!(why.starts_with("bingx: "), "{why}");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    until(&core, "r8DOGE", stands).await;
    assert!(!tried(&core, "r8DOGE"));
    quote(&core, "bingx", "USDC").await;
    assert_eq!(until(&core, "r8DOGE", gone).await.cur(), Some("USDT"));
    assert!(tried(&core, "r8DOGE"));
}

/// Общий возврат группы не состоялся до перезапуска: найденная при запуске часть подписана валютой продажи.
#[tokio::test]
async fn part_found_at_start_is_signed() {
    let path = dir("770-drift-load");
    let (core, _j) = start(&path, None).await;
    mark(&core, "mexc", "USDT");
    let mut x = sold("r9DOGE");
    (x.step, x.qty) = (Step::Closed, Decimal::ZERO);
    x.group = Some(Box::new(DealGroup::new("r9DOGE")));
    assert!(hold_parts(&mut x, vec![(v("mexc"), Decimal::from(300))]).is_empty());
    save(&core, &x).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(core);
    let (core, _j) = start(&path, None).await;
    assert_eq!(until(&core, "r9DOGE", gone).await.cur(), Some("USDT"));
}

/// Повторов нет: «не вернулись» с причиной; «Перегнать» до исправления отвечает ею же и ничего не начинает.
#[tokio::test]
async fn manual_return_is_refused_with_reason() {
    let (core, _j) = start(&dir("770-drift-manual"), None).await;
    quote(&core, "mexc", "USDC").await;
    let mut x = sold("r3DOGE");
    tokio::time::sleep(Duration::from_millis(20)).await;
    quote(&core, "mexc", "USDT").await;
    mark(&core, "mexc", "USDC");
    finish(&core, &mut x, Step::Closed, "продано (выгодно)").await;
    lost(&until(&core, "r3DOGE", gone).await, &["mexc: ", STANDS]);
    let retry = || A::UsdtRetry { deal_id: "r3DOGE".into(), not_sent: None, small: false };
    let e = press(&core, retry()).await.unwrap_err();
    assert!(e.contains(STANDS), "{e}");
    until(&core, "r3DOGE", gone).await;
    quote(&core, "mexc", "USDC").await;
    press(&core, retry()).await.unwrap();
}

/// Критик П6.1, Н1: отметка биржи — USDT, основную сменили на USDC, и сделка шла в USDC; человек ввёл «Продано вручную» больше вложенного, ввод не проверен
/// (hold = нет). Сомнение о вводе ведёт к человеку, а не к отправке, в какой бы валюте ни была часть: попытки нет, и ввод видят все проверки.
#[tokio::test]
async fn unproven_input_waits_for_human_in_any_currency() {
    let (core, _j) = start(&dir("770-drift-input"), Some((1, 1))).await;
    quote(&core, "mexc", "USDC").await;
    mark(&core, "mexc", "USDT");
    tokio::time::sleep(Duration::from_millis(20)).await;
    // Ввод 50 — в выручку той же функцией, что у «Продано вручную» (manual_own/sold.rs): к 300 продажи бота.
    let with_input = async |id: &str, hold: bool| {
        let mut x = sold(id);
        add(&core, &mut x, &v("mexc"), &Cash::Base, Decimal::from(50)).await;
        x.human_sales = vec![HumanSale {
            venue: v("mexc"), qty: Decimal::ONE, amount: Decimal::from(50), share: Decimal::from(10), hold, seen: false, saved: false, by: "человек".into(), at: chrono::Utc::now(), cur: None }];
        x
    };
    let (mut x, mut ok) = (with_input("s1DOGE", false).await, with_input("s2DOGE", true).await);
    finish(&core, &mut x, Step::Closed, "продано вручную").await;
    let s = until(&core, "s1DOGE", gone).await;
    lost(&s, &["ввод не проверен по рынку"]);
    assert_eq!((s.cur(), s.amount()), (Some("USDC"), Decimal::from(350)));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let gone_out = |id: &str| lines(&core, id).iter().any(|l| l.contains("возврат USDC 350") && l.contains("начат"));
    assert!(!gone_out("s1DOGE") && !tried(&core, "s1DOGE"), "{:#?}", lines(&core, "s1DOGE"));
    // Ввод виден всем проверкам этой части; в резерве — без него.
    let at = Spot::from(&v("mexc"));
    assert!(hold::at(&core, Some("s1DOGE"), &at) && hold::no_retry(&core, "s1DOGE", &at).is_some());
    assert_eq!(held(&core, &v("mexc"), None, "USDC").amount, Decimal::from(300));
    let s = &core.inner.deps.settings;
    s.set("usdt.return_tolerance_usd", Scope::Venue("mexc".into()), Some(json!("2")), "тест").await.unwrap();
    let going = |d: &mut Deal| put(d, UsdtReturn::start(Decimal::from(350), &at, v("bingx"), None));
    going(core.inner.deals.lock().unwrap().get_mut("s1DOGE").unwrap());
    assert_eq!(hold::slack(&core, Some("s1DOGE"), &at, Decimal::from(350)), Decimal::from(2));
    // Проверенный ввод едет сам, как раньше.
    finish(&core, &mut ok, Step::Closed, "продано вручную").await;
    until(&core, "s2DOGE", gone).await;
    assert!(gone_out("s2DOGE"), "{:#?}", lines(&core, "s2DOGE"));
}
