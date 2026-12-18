//! Файл: tests/minout_probe_526.rs
//! Что проверяет: решение 526 на записанных данных.
//! - Журнал бота BILL 14.12 (сделка 20261214223348961BILL): «проба исполнителя откатилась — код 3: execution
//!   reverted: 0x  доля 1: minOut 25.444656837740628141 USDT, ожидалось 25.572519 USDT, модельный налог монеты 0%
//!   доля 2: minOut 25.402107001458856081 USDT, ожидалось 25.529756 USDT…»; оценка «здесь 50.89 / mexc 50.15»;
//!   /api/dex/dry-swap той же продажи — sim_out 49.4755 USDT.
//! - Журнал бота PIG 09.11 (tests/remeasure_247.rs, docs/notes/pig-minout-2026-11-09.md): «код 3: execution reverted:
//!   minOut; доля 1: minOut 101.590829 USDT, ожидалось 102.101336 USDT, модельный налог монеты 4.0003%».
//! - Ответ узла BSC с непустым hex-откатом: tests/data/executor_v5_bsc_live_2026-11-23/summary.json (quoter_err).
//!
//! Синтетика (честно): усечённые формы текста BILL («execution reverted», «execution reverted:») — перебор формы
//! одной записанной строки; CallResult собран из текста журнала, а не из сырого ответа eth_simulateV1 (записанных
//! ответов исполнителя v5/v6 с пустым откатом и с minOut 1 ед. нет — docs/TASKS.md). R пробы взят из dry-swap BILL.

use std::str::FromStr;

use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::manual_relay::{Pick, pick};
use arb::core::relay_probe::{Here, here};
use arb::core::types::{StuckAlert, VenueId};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::sell_probe::{SellProbe, has_node_min_out};
use arb::notify::human as hu;
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::exec::executor::remeasure::is_min_out;
use arb::venues::bsc_dex::exec::executor::remeasure_bare::{fact, is_bare_revert, tag};

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Текст отказа BILL 14.12 из журнала бота (без метки 526 — запись до решения).
const BILL: &str = "проба исполнителя откатилась — код 3: execution reverted: 0x; доля 1: minOut 25.444656837740628141 USDT, ожидалось 25.572519 USDT, модельный налог монеты 0%; доля 2: minOut 25.402107001458856081 USDT, ожидалось 25.529756 USDT, модельный налог монеты 0%";
/// Текст отказа PIG 09.11 из журнала бота.
const PIG: &str = "проба исполнителя откатилась — код 3: execution reverted: minOut; доля 1: minOut 101.590829 USDT, ожидалось 102.101336 USDT, модельный налог монеты 4.0003%";

fn reverted(err: Value) -> CallResult {
    serde_json::from_value(json!({"status": "0x0", "returnData": "0x", "gasUsed": "0x1", "error": err})).unwrap()
}

fn bill_exp() -> Vec<(Decimal, Decimal)> {
    vec![(d("25.572519"), d("0")), (d("25.529756"), d("0"))]
}

#[test]
fn bare_revert_classifier() {
    // BILL: «код 3: execution reverted: 0x», данных у узла BSC нет.
    assert!(is_bare_revert(&reverted(json!({"code": 3, "message": "execution reverted: 0x"}))));
    // Синтетика: усечённые формы той же строки.
    assert!(is_bare_revert(&reverted(json!({"code": 3, "message": "execution reverted"}))));
    assert!(is_bare_revert(&reverted(json!({"code": 3, "message": "execution reverted:"}))));
    // Не пустой: текст minOut (PIG), другой код, непустой hex (записанный ответ узла, с данными и без поля data).
    assert!(!is_bare_revert(&reverted(json!({"code": 3, "message": "execution reverted: minOut"}))));
    assert!(!is_bare_revert(&reverted(json!({"code": -32015, "message": "execution reverted: 0x"}))));
    let s: Value = serde_json::from_str(
        &std::fs::read_to_string("tests/data/executor_v5_bsc_live_2026-11-23/summary.json").unwrap(),
    )
    .unwrap();
    // Запись усечена (строка quoter_err обрезана после поля message) — берётся сам текст узла.
    let q = s[5]["quoter_err"].as_str().unwrap();
    let head = "\"message\": \"";
    let i = q.find(head).unwrap() + head.len();
    let msg = &q[i..i + q[i..].find('"').unwrap()];
    assert!(msg.starts_with("execution reverted: 0x6190b2b0"));
    assert!(!is_bare_revert(&reverted(json!({"code": 3, "message": msg}))));
    // Успех — не откат.
    let ok: CallResult = serde_json::from_value(json!({"status": "0x1", "returnData": "0x", "gasUsed": "0x1"})).unwrap();
    assert!(!is_bare_revert(&ok));
    // PIG — по тексту, как раньше.
    assert!(is_min_out(&reverted(json!({"code": 3, "message": "execution reverted: minOut"}))));
}

#[test]
fn probe_fact_reaches_alert_text() {
    // Ошибка адаптера (NoRoute с текстом BILL) + факт пробы → текст, который ядро кладёт в StuckAlert.error
    // (core/sell_unsent.rs: e.message; core/manual_sell.rs: e.message), — факт разбирается обратно.
    let p = fact(true, Some(d("49.4755")), &bill_exp(), "USDT", (73_000_000, 1_765_750_428));
    let e = tag(GatewayError::new(ErrorCode::NoRoute, None, BILL), &p, &bill_exp());
    assert!(e.message.contains("реальный выход пробы 49.4755 USDT при модели 51.102275 USDT (доли модели: 25.572519 + 25.529756)"));
    let alert_error = e.message.clone();
    assert_eq!(SellProbe::parse(&alert_error), Some(p.clone()));
    assert!(hu::min_out_failed(Some(&alert_error)));
    // Через Display шлюза («продажа не прошла: {e}», причина алерта) — тоже.
    assert_eq!(SellProbe::parse(&format!("продажа не прошла: {e}")), Some(p));
    // Ревью 526: в Telegram метки нет, человеческая строка есть.
    let shown = arb::notify::reason::human(&alert_error).text;
    assert!(!shown.contains("[проба 526:"));
    assert!(arb::gateway::sell_probe::strip(&alert_error).contains("реальный выход пробы 49.4755 USDT"));
    // Не minOut (проба с 1 ед. откатилась) — признака нет.
    let n = fact(false, None, &bill_exp(), "USDT", (1, 2));
    let e = tag(GatewayError::new(ErrorCode::NoRoute, None, BILL), &n, &bill_exp());
    assert!(!hu::min_out_failed(Some(&e.message)));
}

#[test]
fn old_alerts_exact_node_text() {
    // Регресс: BILL без метки — «доля 1: minOut …» больше не даёт ложный minOut.
    assert!(!hu::min_out_failed(Some(BILL)));
    assert!(hu::min_out_hint(Some(BILL)).is_none());
    // PIG (v3/v4 со строками) — как раньше.
    assert!(hu::min_out_failed(Some(PIG)));
    assert!(has_node_min_out("код 3: execution reverted: minOut"));
    assert!(!has_node_min_out("execution reverted: minOutX"));
}

#[test]
fn relay_here_by_probe_bill() {
    // BILL: здесь 50.89 (модель), mexc 50.15. Валовой выход котировки — модель пробы (сумма долей), R — dry-swap.
    let p = fact(true, Some(d("49.4755")), &bill_exp(), "USDT", (1, 2));
    let mexc = vec![(VenueId("mexc".into()), d("50.15"))];
    let h = here(Some(&p), Some(d("50.89")), Some(d("51.102275")), Some("USDT"));
    let Here::Capped(v, _) = h else { panic!("{h:?}") };
    assert_eq!(v.round_dp(6), d("49.263225"));
    assert_eq!(pick(Some(v), &mexc), Pick::There(VenueId("mexc".into()), d("50.15")));
    // Без факта — как раньше (модель 50.89 → здесь).
    assert_eq!(here(None, Some(d("50.89")), None, Some("USDT")), Here::Model);
    assert_eq!(pick(Some(d("50.89")), &mexc), Pick::Here);
    // Проба без R — исключено → перегон.
    let n = fact(true, None, &bill_exp(), "USDT", (1, 2));
    assert!(matches!(here(Some(&n), Some(d("50.89")), None, Some("USDT")), Here::Excluded(_)));
    assert_eq!(pick(None, &mexc), Pick::There(VenueId("mexc".into()), d("50.15")));
    // К1: исключено и целей нет — pick дал бы Here (поэтому manual_relay останавливает до pick).
    assert_eq!(pick(None, &[]), Pick::Here);
    // Н1 ревью: единица пробы не USDT — R не сравнивается, «здесь» по модели (не исключено: без целей — Here, как до 526).
    let u = fact(true, Some(d("49.4755")), &bill_exp(), "USDC", (1, 2));
    assert!(matches!(here(Some(&u), Some(d("50.89")), Some(d("51.1")), Some("USDT")), Here::ModelNote(_)));
    // Перенос в линию 1218 (LEDGER_QUOTE нет, решение 530): сравнение с валютой сети сделки. Сеть с валютой USDC и проба
    // в USDC — сравнивается (те же числа BILL → тот же итог); валюта сети не задана — по модели, как «не та единица».
    let Here::Capped(c, _) = here(Some(&u), Some(d("50.89")), Some(d("51.102275")), Some("USDC")) else { panic!() };
    assert_eq!(c.round_dp(6), d("49.263225"));
    assert!(matches!(here(Some(&p), Some(d("50.89")), Some(d("51.1")), None), Here::ModelNote(_)));
}

#[test]
fn old_stuck_alert_reads() {
    // Запись алерта до решения 526 (поля решения 177) с текстом BILL — читается, факта нет.
    let a: StuckAlert = serde_json::from_value(json!({
        "id": "00000000-0000-4000-8000-000000000000", "deal_id": "20261214223348961BILL",
        "venue": "bsc_dex", "asset": {"ticker": "BILL", "bsc_contract": null}, "qty": "1",
        "loss_pct": null, "reason": "продажа не прошла", "at": "2026-12-14T22:40:00Z",
        "error": BILL, "attempts": 11
    }))
    .unwrap();
    assert!(SellProbe::parse(a.error.as_deref().unwrap()).is_none());
    assert!(!hu::min_out_failed(a.error.as_deref()));
}
