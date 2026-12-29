//! Файл: tests/cash_return_drift_770.rs
//! Что проверяет: решение 770 (критик П2.1, М5; критик П2.2, О1, М3) — возврат выручки уходит только в той валюте, в которой она получена.
//! Основную валюту биржи меняли и до отметки venue.quote_base_fixed, и мимо неё (откат на прежнюю сборку):
//! - часть без подписи с выручкой в валюте отметки стоит с причиной, повторы целы; настройку исправили — идёт сама, и после перезапуска;
//! - часть без подписи с выручкой в другой валюте или неясно в какой — «не вернулись», сама не уходит и после исправления;
//! - новая часть при заданном списке подписана валютой продажи и подпись не теряет; «Перегнать» другую валюту не отправляет;
//! - причина называет биржу, обе валюты и что делать; пока часть ждала, её закрыл человек — запись остаётся его.
//!
//! Проверка механизма, не запись: ядро на настоящей SQLite без площадок в реестре — попытка перегона кончается до вывода.
//! Куски общего возврата группы — tests/core_piece_drift_770.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/sold_587_common.
mod sold_587_common;

use std::time::Duration;

use arb::core::Core;
use arb::core::cash_return_retry::resume;
use arb::core::cash_return_state::{UsdtReturn, set};
use arb::core::deal::{Deal, Step};
use arb::core::ledger::finish;
use arb::core::types::ManualAction as A;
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
            let e = press(&core, A::UsdtRetry { deal_id: id.into(), not_sent: None }).await.unwrap_err();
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
    let e = press(&core, A::UsdtRetry { deal_id: "q5DOGE".into(), not_sent: None }).await.unwrap_err();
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
    let e = press(&core, A::UsdtRetry { deal_id: "q6DOGE".into(), not_sent: None }).await.unwrap_err();
    assert!(e.contains("mexc: выручка получена в USDT, а основная валюта биржи (venue.quote_asset) — USDC"), "{e}");
    // Валюта менялась между началом сделки и продажей — перегон не начинается.
    let mut x = sold("q7DOGE");
    x.started_at -= chrono::Duration::seconds(60);
    finish(&core, &mut x, Step::Closed, "продано (выгодно)").await;
    lost(&until(&core, "q7DOGE", gone).await, &["mexc: ", "неясно", HAND]);
    assert!(!tried(&core, "q7DOGE"));
    // Списка не было — запись как раньше, без подписи.
    let (core, _j) = start(&dir("770-drift-none"), Some((1, 1))).await;
    finish(&core, &mut sold("q8DOGE"), Step::Closed, "продано (выгодно)").await;
    assert_eq!(until(&core, "q8DOGE", gone).await.cur(), None);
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
    let retry = || A::UsdtRetry { deal_id: "r3DOGE".into(), not_sent: None };
    let e = press(&core, retry()).await.unwrap_err();
    assert!(e.contains(STANDS), "{e}");
    until(&core, "r3DOGE", gone).await;
    quote(&core, "mexc", "USDC").await;
    press(&core, retry()).await.unwrap();
}
