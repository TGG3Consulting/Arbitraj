//! Файл: tests/deposit_unread_562.rs
//! Что проверяет: решение 562 (Р14 и самоснятие, судья §9) — чистая логика ядра, без площадок:
//! (Т6б) transfer_unread::decide: BadResponse с записью нашего перевода в сыром ответе → у биржи PauseVenue (второй раз
//!   — Nothing), у DEX PauseWallet (решение 618); BadResponse без хеша дважды → Quarantine{repeat}; между ними RateLimited — всё
//!   равно Quarantine; между ними DepositNotCredited или readable — Nothing; разные виды — Nothing; правка 1 критика —
//!   второе чтение той же общей страницы (раньше venue.status_poll_ms после учтённого) повтором не считается;
//! (Т6в) новый вид паузы DepositUnread на Risk (образец tests/withdraw_limit_t85.rs): «только человек», проверка
//!   подключения не снимает; поверх Errors / Rule / NoFact отметка — DepositUnread; поверх сверки — отметка сверки
//!   снята; поверх Outcome — «прежняя» и возвращается после выяснения; Outcome поверх неё — возвращается; правка 2 —
//!   причина другой паузы дописывается при отметке «только человек»; правка 3 — более слабая не вытесняет «прежнюю»;
//! (М1–М5 дополнения) учёт deposit_unread_open: один перевод → Lifted, повтор → Gone; хеш «0x…» и «…:0» — один перевод;
//!   два перевода → Kept{1}, затем Lifted; «Снять паузу» → учёт пуст, Gone; поверх WithdrawLimit — пауза стоит
//!   (Other); поверх Outcome с нашей «прежней» — prior снят, после выяснения паузы нет.
//! (Б1 проверки реализации) 200 ошибок подряд поверх DepositUnread — у причины одна часть «также» на вид, длина не
//!   растёт.
//! Данные: сырой ответ — записанная запись depositHist Phemex 15.12.2026 (tests/data/phemex_deposit_2026-12-15/
//! depositHist_page.json, первая запись страницы целиком — так её кладёт адаптер в ошибку разбора); тексты ошибок — журнал
//! бота инцидента 15.12 (решение 562); интервал 500 мс — значение venue.status_poll_ms [phemex] на боте в момент
//! инцидента; моменты времени задаёт тест (проверка механизма, М).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (transfer_unread, auto_pause, deposit_unread_open, outcome_open, risk), arb::gateway.

use std::time::{Duration, Instant};

use arb::core::auto_pause::{self as ap, Kind};
use arb::core::deposit_unread_open::{self as du, Lift};
use arb::core::outcome_open as open;
use arb::core::risk::Risk;
use arb::core::transfer_unread::{Act, Unread, decide};
use arb::core::types::VenueId;
use arb::gateway::errors::{ErrorCode as C, GatewayError};
use chrono::{TimeZone, Utc};

/// Записанная запись депозита Phemex (первая на странице) и её хеш (txHash).
fn record() -> (String, String) {
    let raw = std::fs::read_to_string("tests/data/phemex_deposit_2026-12-15/depositHist_page.json")
        .unwrap();
    let line: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let page: serde_json::Value = serde_json::from_str(line["m"].as_str().unwrap()).unwrap();
    let rec = &page["data"][0];
    let tx = rec["txHash"].as_str().unwrap().to_string();
    (rec.to_string(), tx)
}

fn err(code: C, msg: &str, raw: Option<&str>) -> GatewayError {
    let e = GatewayError::new(code, Some(VenueId("phemex".into())), msg);
    match raw {
        Some(r) => e.with_raw(r),
        None => e,
    }
}

/// Текст журнала инцидента 15.12 (22:30:04.357).
const UNREAD: &str = "Phemex: непонятный ответ: нет поля amountEv";

#[test]
fn decide_found_and_repeat() {
    let (rec, tx) = record();
    let t0 = Instant::now();
    let every = Some(Duration::from_millis(500));
    let found = err(C::BadResponse, UNREAD, Some(&rec));
    // (а) у биржи: пауза одной попыткой на перевод.
    let mut m = Unread::default();
    assert_eq!(
        decide(&mut m, &found, &tx, true, t0, every),
        Act::PauseVenue
    );
    assert_eq!(decide(&mut m, &found, &tx, true, t0, every), Act::Nothing);
    // (а) у DEX — пауза кошелька одной попыткой на перевод (решение 618).
    let mut m = Unread::default();
    for want in [Act::PauseWallet, Act::Nothing] {
        assert_eq!(decide(&mut m, &found, &tx, false, t0, every), want);
    }
    // Чужой хеш в записи — не (а): это (б), первый раз — ничего.
    let mut m = Unread::default();
    let other = format!("{}ff", &tx[..tx.len() - 2]);
    assert_eq!(
        decide(&mut m, &found, &other, true, t0, every),
        Act::Nothing
    );

    // (б): тот же вид дважды через интервал → карантин; между ними отказ паузы 429 — память не трогает.
    let bad = err(C::BadResponse, UNREAD, None);
    let limit = err(
        C::RateLimited,
        "Phemex: пауза после HTTP 429 — ещё 9731 мс запросы не отправляются",
        None,
    );
    let t1 = t0 + Duration::from_millis(600);
    let mut m = Unread::default();
    assert_eq!(decide(&mut m, &bad, &tx, true, t0, every), Act::Nothing);
    assert_eq!(decide(&mut m, &limit, &tx, true, t0, every), Act::Nothing);
    assert_eq!(
        decide(&mut m, &bad, &tx, true, t1, every),
        Act::Quarantine { found: false }
    );
    // Правка 1 критика: второе чтение той же страницы (раньше интервала) — не повтор; через интервал — повтор.
    let mut m = Unread::default();
    assert_eq!(decide(&mut m, &bad, &tx, true, t0, every), Act::Nothing);
    let early = t0 + Duration::from_millis(100);
    assert_eq!(decide(&mut m, &bad, &tx, true, early, every), Act::Nothing);
    assert_eq!(
        decide(&mut m, &bad, &tx, true, t1, every),
        Act::Quarantine { found: false }
    );
    // Интервал не задан — любой следующий ответ новый.
    let mut m = Unread::default();
    decide(&mut m, &bad, &tx, true, t0, None);
    assert_eq!(
        decide(&mut m, &bad, &tx, true, t0, None),
        Act::Quarantine { found: false }
    );
    // Между ними читаемый ответ («пока не виден») или Ok без зачисления — память сброшена.
    let unseen = err(
        C::DepositNotCredited,
        "Депозит 0x1 пока не виден Phemex",
        None,
    );
    let mut m = Unread::default();
    decide(&mut m, &bad, &tx, true, t0, every);
    assert_eq!(decide(&mut m, &unseen, &tx, true, t1, every), Act::Nothing);
    assert_eq!(
        decide(&mut m, &bad, &tx, true, t1 + t1.duration_since(t0), every),
        Act::Nothing
    );
    let mut m = Unread::default();
    decide(&mut m, &bad, &tx, true, t0, every);
    m.readable();
    assert_eq!(decide(&mut m, &bad, &tx, true, t1, every), Act::Nothing);
    // Разные виды подряд — ничего.
    let mut m = Unread::default();
    let status = err(
        C::BadResponse,
        "Phemex: непонятный ответ: неизвестный статус депозита Odd",
        None,
    );
    decide(&mut m, &bad, &tx, true, t0, every);
    assert_eq!(decide(&mut m, &status, &tx, true, t1, every), Act::Nothing);
}

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 15, 22, 30, 4).unwrap()
}

#[test]
fn deposit_unread_kind_on_risk() {
    let v = VenueId("phemex".into());
    // Только человек; проверка подключения не снимает.
    let mut r = Risk::default();
    assert!(ap::pause_venue(
        &mut r,
        &v,
        "наша".into(),
        Kind::DepositUnread,
        t0()
    ));
    assert!(ap::human_only(&r, &v));
    let m = r.venue_auto[&v].clone();
    assert!(!ap::due(&m, t0() + chrono::Duration::days(1), Some(0)));
    assert!(!ap::lift_venue(&mut r, &v, &m));
    // Ошибки и правило поверх — отметка остаётся, причина дописана (правка 2).
    ap::pause_venue(&mut r, &v, "3 ошибок подряд".into(), Kind::Errors, t0());
    assert_eq!(r.venue_auto[&v].kind, Kind::DepositUnread);
    assert_eq!(r.venue_paused[&v], "наша; также: 3 ошибок подряд");
    // Поверх Errors / Rule / NoFact — отметка становится DepositUnread, причина — наша.
    for k in [Kind::Errors, Kind::Rule, Kind::NoFact] {
        let mut r = Risk::default();
        ap::pause_venue(&mut r, &v, "их".into(), k, t0());
        assert!(ap::pause_venue(
            &mut r,
            &v,
            "наша".into(),
            Kind::DepositUnread,
            t0()
        ));
        assert_eq!(r.venue_auto[&v].kind, Kind::DepositUnread);
        assert_eq!(r.venue_paused[&v], "наша");
    }
    // Поверх сверки — отметка сверки снята.
    let mut r = Risk::default();
    r.venue_paused.insert(v.clone(), "сверка".into());
    r.reconcile_venues.insert(v.clone());
    ap::pause_venue(&mut r, &v, "наша".into(), Kind::DepositUnread, t0());
    assert!(!r.reconcile_venues.contains(&v));
    assert_eq!(r.venue_auto[&v].kind, Kind::DepositUnread);
    // Поверх Outcome — «прежняя», возвращается после выяснения.
    let mut r = Risk::default();
    let prior = open::prior(&r, &v);
    ap::pause_venue(&mut r, &v, "исход".into(), Kind::Outcome, t0());
    open::register(&mut r, &v, Some("k1"), prior);
    ap::pause_venue(&mut r, &v, "наша".into(), Kind::DepositUnread, t0());
    assert_eq!(r.venue_auto[&v].kind, Kind::Outcome);
    assert_eq!(open::resolved(&mut r, &v, "k1"), open::Lift::Lifted);
    assert_eq!(r.venue_auto[&v].kind, Kind::DepositUnread);
    assert_eq!(r.venue_paused[&v], "наша");
    // Outcome поверх нашей — наша возвращается.
    let mut r = Risk::default();
    ap::pause_venue(&mut r, &v, "наша".into(), Kind::DepositUnread, t0());
    let prior = open::prior(&r, &v);
    ap::pause_venue(&mut r, &v, "исход".into(), Kind::Outcome, t0());
    open::register(&mut r, &v, Some("k2"), prior);
    assert_eq!(open::resolved(&mut r, &v, "k2"), open::Lift::Lifted);
    assert_eq!(r.venue_auto[&v].kind, Kind::DepositUnread);
    // Правка 3: лимит вывода — «прежняя»; наша (слабее) её не вытесняет.
    let mut r = Risk::default();
    let prior = open::prior(&r, &v);
    ap::pause_venue(&mut r, &v, "исход".into(), Kind::Outcome, t0());
    open::register(&mut r, &v, Some("k3"), prior);
    ap::pause_venue(&mut r, &v, "лимит".into(), Kind::WithdrawLimit, t0());
    ap::pause_venue(&mut r, &v, "наша".into(), Kind::DepositUnread, t0());
    assert_eq!(open::resolved(&mut r, &v, "k3"), open::Lift::Lifted);
    assert_eq!(r.venue_auto[&v].kind, Kind::WithdrawLimit);
    assert_eq!(r.venue_paused[&v], "лимит");
}

/// Пауза (а) с учётом перевода — как transfer_unread_stop.rs (одним захватом).
fn put(r: &mut Risk, v: &VenueId, tx: &str, deal: &str) -> bool {
    let fresh = ap::pause_venue(r, v, format!("{deal}: наша"), Kind::DepositUnread, t0());
    du::register(r, v, tx, deal);
    fresh
}

#[test]
fn self_lift_owner_only() {
    let v = VenueId("phemex".into());
    let (a, b) = ("0xAB01", "0xAB02");
    // М1: один перевод → Lifted; повтор → Gone.
    let mut r = Risk::default();
    assert!(put(&mut r, &v, a, "D1"));
    assert_eq!(
        du::credited(&mut r, &v, a),
        Lift::Lifted {
            deals: vec!["D1".into()]
        }
    );
    assert!(!r.venue_paused.contains_key(&v) && !r.venue_auto.contains_key(&v));
    assert_eq!(du::credited(&mut r, &v, a), Lift::Gone);
    // М2: «0xAB01» при постановке и «ab01:0» при снятии — один перевод.
    let mut r = Risk::default();
    put(&mut r, &v, a, "D1");
    assert!(matches!(
        du::credited(&mut r, &v, "ab01:0"),
        Lift::Lifted { .. }
    ));
    // М3: два перевода → Kept{1}, затем Lifted со всеми сделками.
    let mut r = Risk::default();
    assert!(put(&mut r, &v, a, "D1"));
    assert!(!put(&mut r, &v, b, "D2"), "пауза уже стояла");
    assert_eq!(du::credited(&mut r, &v, a), Lift::Kept { left: 1 });
    assert!(r.venue_paused.contains_key(&v));
    assert_eq!(
        du::credited(&mut r, &v, b),
        Lift::Lifted {
            deals: vec!["D1".into(), "D2".into()]
        }
    );
    // М4: «Снять паузу» человеком → учёт пуст; зачисление → Gone.
    let mut r = Risk::default();
    put(&mut r, &v, a, "D1");
    r.venue_paused.remove(&v);
    r.venue_auto.remove(&v);
    du::forget(&mut r, &v);
    assert_eq!(du::credited(&mut r, &v, a), Lift::Gone);
    // М5: поверх WithdrawLimit — учёт пуст, пауза лимита стоит.
    let mut r = Risk::default();
    put(&mut r, &v, a, "D1");
    ap::pause_venue(&mut r, &v, "лимит".into(), Kind::WithdrawLimit, t0());
    assert_eq!(
        du::credited(&mut r, &v, a),
        Lift::Other {
            deals: vec!["D1".into()],
            kind: Some(Kind::WithdrawLimit)
        }
    );
    assert_eq!(r.venue_auto[&v].kind, Kind::WithdrawLimit);
    assert!(r.deposit_unread.is_empty());
    // М5: поверх Outcome с нашей «прежней» — prior снят, после выяснения паузы нет.
    let mut r = Risk::default();
    put(&mut r, &v, a, "D1");
    let prior = open::prior(&r, &v);
    ap::pause_venue(&mut r, &v, "исход".into(), Kind::Outcome, t0());
    open::register(&mut r, &v, Some("k"), prior);
    assert!(matches!(
        du::credited(&mut r, &v, a),
        Lift::Other {
            kind: Some(Kind::Outcome),
            ..
        }
    ));
    assert_eq!(open::resolved(&mut r, &v, "k"), open::Lift::Lifted);
    assert!(!r.venue_paused.contains_key(&v), "наша не вернулась");
}

/// Б1 проверки реализации: risk::on_error ставит паузу на каждой ошибке после предела с растущим N — поверх отметки
/// «только человек» причина не растёт: одна часть на вид причины.
#[test]
fn reason_does_not_grow() {
    let v = VenueId("phemex".into());
    let mut r = Risk::default();
    ap::pause_venue(&mut r, &v, "D1: наша".into(), Kind::DepositUnread, t0());
    let mut lens = Vec::new();
    for n in 1..=200 {
        let why = format!("{n} ошибок подряд — предел 3");
        ap::pause_venue(&mut r, &v, why, Kind::Errors, t0());
        lens.push(r.venue_paused[&v].len());
    }
    let text = &r.venue_paused[&v];
    assert_eq!(text, "D1: наша; также: 200 ошибок подряд — предел 3");
    assert_eq!(text.matches("также").count(), 1);
    assert_eq!(
        lens[100], lens[198],
        "длина не растёт (числа одной разрядности)"
    );
    // Другой вид причины — отдельная часть; тот же — заменяет.
    ap::pause_venue(&mut r, &v, "правило шлюза №4".into(), Kind::Rule, t0());
    ap::pause_venue(&mut r, &v, "правило шлюза №5".into(), Kind::Rule, t0());
    assert_eq!(
        r.venue_paused[&v],
        "D1: наша; также: 200 ошибок подряд — предел 3; также: правило шлюза №5"
    );
}
