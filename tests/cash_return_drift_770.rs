//! Файл: tests/cash_return_drift_770.rs
//! Что проверяет: решение 770 (критик П2.1, М5) — основную валюту биржи сменили мимо отметки (откат на прежнюю сборку): возврат выручки
//! без подписи валюты стоит, причина — в состоянии части (экран сделки) и хронологии, повторы не тратятся; настройку исправили — возврат
//! идёт сам, и после перезапуска тоже. Часть с подписью валюты и биржи без расхождения — как обычно. «Перегнать» отвечает той же причиной.
//! Проверка механизма, не запись: ядро на настоящей SQLite без площадок в реестре — попытка перегона кончается до вывода.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/usdt_return_common.
mod usdt_return_common;

use std::time::Duration;

use arb::core::Core;
use arb::core::cash_return_retry::resume;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::Step;
use arb::core::ledger::finish;
use arb::core::types::VenueId;
use arb::settings::scope::Scope;
use arb::settings::venue_quotes::FIXED;
use rust_decimal::Decimal;
use serde_json::json;
use usdt_return_common::{dir, doge, start, wait_state};

const STANDS: &str = "основная валюта (venue.quote_asset) — USDT, а старые записи биржи — в USDC";

/// Отметка основной валюты биржи мимо правил записи человека — как после отката.
fn mark(core: &Core, venue: &str, ticker: &'static str) {
    core.inner.deps.settings.mark_now(FIXED, Scope::Venue(venue.into()), move |_| Some(json!(ticker)), "тест").unwrap();
}

fn lines(core: &Core, id: &str) -> Vec<String> {
    core.deals().into_iter().find(|d| d.id == id).unwrap().timeline.into_iter().map(|(_, t)| t).collect()
}

fn gone(s: &UsdtReturn) -> bool {
    matches!(s, UsdtReturn::NotReturned { .. })
}

fn stands(s: &UsdtReturn) -> bool {
    matches!(s, UsdtReturn::Retrying { tries: 0, why, .. } if why.contains(STANDS))
}

/// Часть «ждёт повтора» в учёте; `cur` — подпись валюты.
fn waiting(core: &Core, id: &str, cur: Option<&str>) {
    let mut x = doge(id);
    x.step = Step::Closed;
    x.usdt_return = Some(UsdtReturn::Retrying {
        amount: Decimal::from(83),
        from: VenueId("mexc".into()),
        to: VenueId("bingx".into()),
        tries: 0,
        why: "сбой".into(),
        cur: cur.map(str::to_string),
        no: None,
    });
    core.inner.deals.lock().unwrap().insert(id.into(), x);
}

/// Расхождение у биржи, где деньги, и у биржи, куда они идут: первая попытка не отправлена, повторы целы, после исправления — сами.
#[tokio::test]
async fn unsigned_return_waits_and_continues() {
    for (venue, id) in [("mexc", "q1DOGE"), ("bingx", "q2DOGE")] {
        let (core, _j) = start(&dir(&format!("770-drift-{venue}")), Some((1, 1))).await;
        mark(&core, venue, "USDC");
        finish(&core, &mut doge(id), Step::Closed, "продано (выгодно)").await;
        let s = wait_state(&core, id, Duration::from_secs(5), stands).await;
        assert!(s.as_ref().is_some_and(stands), "{venue}: {s:?}");
        // Две паузы повтора: ни одной попытки.
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let t = lines(&core, id);
        assert!(wait_state(&core, id, Duration::ZERO, stands).await.as_ref().is_some_and(stands), "{venue}: {t:#?}");
        assert!(!t.iter().any(|l| l.contains("попытка 1")), "{venue}: {t:#?}");
        assert!(t.iter().any(|l| l.contains(STANDS)), "{venue}: {t:#?}");
        mark(&core, venue, "USDT");
        let s = wait_state(&core, id, Duration::from_secs(30), gone).await;
        let t = lines(&core, id);
        assert!(s.as_ref().is_some_and(gone) && t.iter().any(|l| l.starts_with("Возврат USDT: попытка 1 из 1")), "{venue}: {s:?} {t:#?}");
        assert!(!t.last().unwrap().contains(STANDS), "{venue}: {t:#?}");
    }
}

/// После перезапуска: часть без подписи стоит с причиной, с подписью — повторяется, как обычно.
#[tokio::test]
async fn signed_return_goes_on_after_restart() {
    let (core, _j) = start(&dir("770-drift-restart"), Some((1, 1))).await;
    mark(&core, "mexc", "USDC");
    waiting(&core, "q3DOGE", None);
    waiting(&core, "q4DOGE", Some("USDT"));
    resume(&core);
    let s = wait_state(&core, "q4DOGE", Duration::from_secs(30), gone).await;
    assert!(s.as_ref().is_some_and(gone), "{s:?}");
    assert!(lines(&core, "q4DOGE").iter().any(|l| l.starts_with("Возврат USDT: попытка 1 из 1")));
    let s = wait_state(&core, "q3DOGE", Duration::from_secs(5), stands).await;
    assert!(s.as_ref().is_some_and(stands), "{s:?}");
    mark(&core, "mexc", "USDT");
    let s = wait_state(&core, "q3DOGE", Duration::from_secs(30), gone).await;
    assert!(s.as_ref().is_some_and(gone), "{s:?}");
}

/// Повторов нет: «не вернулись» с причиной; «Перегнать» до исправления отвечает ею же и ничего не начинает.
#[tokio::test]
async fn manual_return_is_refused_with_reason() {
    use arb::core::types::ManualAction as A;
    let (core, _j) = start(&dir("770-drift-manual"), None).await;
    mark(&core, "mexc", "USDC");
    finish(&core, &mut doge("q5DOGE"), Step::Closed, "продано (выгодно)").await;
    let why = |s: &UsdtReturn| matches!(s, UsdtReturn::NotReturned { why, .. } if why.contains(STANDS));
    let s = wait_state(&core, "q5DOGE", Duration::from_secs(5), why).await;
    assert!(s.as_ref().is_some_and(why), "{s:?}");
    let press = || A::UsdtRetry { deal_id: "q5DOGE".into(), not_sent: None };
    let e = arb::core::manual_cash::command(&core, &press(), "тест").await.unwrap().unwrap_err();
    assert!(e.contains(STANDS), "{e}");
    assert!(wait_state(&core, "q5DOGE", Duration::ZERO, gone).await.as_ref().is_some_and(gone));
    mark(&core, "mexc", "USDT");
    arb::core::manual_cash::command(&core, &press(), "тест").await.unwrap().unwrap();
}
