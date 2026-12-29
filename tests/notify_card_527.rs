//! Файл: tests/notify_card_527.rs
//! Что проверяет: решение 527 — карточка сделки («Монета», «Путь», «Где сейчас») в «Проблемная сделка N из M»
//! (notify/ctl/card.rs) и в пачках «Ручного управления» (notify/mirror_view.rs), ревью: пачка, не влезающая в
//! предел Telegram с карточками, уходит без карточек — у дальних записей не обрезаются «Сделка: <id>» и поля.
//! Данные: записанного файла сделки BILL 20261215102855498BILL в tests/data нет; берётся ближайший записанный живой
//! случай с DEX-шагом и застрявшей монетой — PIG 09.11 (сделка 20261109202626272PIG, mexc → bsc_dex, куплено
//! 7453353189, зачислено 7065220091, отказ продажи из журнала бота; числа — из tests/remeasure_247.rs и
//! tests/notify_alert_251.rs). Запись и карточка строятся кодом ядра (manual_rows::alert_record, deal_card::card).
//! Перенос 527 в линию 1218: сделка цикла DEX ↔ DEX (core/cycle_deal.rs: buy_on = sell_on = площадка DEX, переводов
//! нет) — «Путь» из одной площадки (тот же PIG, форма сделки цикла: М, проверено только тестами, теоретически).

use std::str::FromStr;

use chrono::{TimeZone, Utc};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::deal::{Deal, Step};
use arb::core::types::{Asset, Direction, ManualRecord, StuckAlert, Transfer, TransferStatus, VenueId};
use arb::notify::alert_card;
use arb::notify::mirror_view::batch_message_for;
use arb::notify::tg_text::fits;

const ID: &str = "20261109202626272PIG";

/// Отказ продажи PIG — текст журнала бота (tests/remeasure_247.rs).
const PIG_ERR: &str = "проба исполнителя откатилась — код 3: execution reverted: minOut; доля 1: minOut 101.590829 USDT, ожидалось 102.101336 USDT, модельный налог монеты 4.0003%";

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

fn asset() -> Asset {
    Asset {
        chain: None,
        ticker: "PIG".into(),
        contract: None,
    }
}

/// Перевод сделки на площадке (зачислен). Ошибок нет.
fn tr(venue: &str, amount: &str) -> Transfer {
    Transfer {
        venue: v(venue),
        asset: asset(),
        network: "BSC".into(),
        amount: d(amount),
        status: TransferStatus::Credited,
        venue_ref: String::new(),
        tx_hash: None,
        fee: None,
        updated_at: Utc::now(),
    }
}

/// PIG 09.11: монета на DEX после перевода с MEXC, ждёт решения человека.
fn pig() -> Deal {
    let dir = Direction {
        asset: asset(),
        buy_on: v("mexc"),
        sell_on: v("bsc_dex"),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    let mut x = Deal::new(ID.into(), dir, json!(null), Decimal::ZERO);
    x.transfers = vec![tr("mexc", "7453353189"), tr("bsc_dex", "7065220091")];
    x.at = v("bsc_dex");
    x.qty = d("7065220091");
    x.step = Step::WaitingHuman;
    x
}

/// Запись «Ручного управления» по застрявшей монете PIG (код ядра). Принимает: id алерта. Ошибок нет.
fn record(alert: &str) -> ManualRecord {
    let a = StuckAlert {
        id: alert.into(),
        deal_id: ID.into(),
        venue: v("bsc_dex"),
        asset: asset(),
        qty: d("7065220091"),
        loss_pct: Some(d("-2.03")),
        loss_usdt: None,
        reason: Some(format!("продажа не прошла: {PIG_ERR}")),
        at: Utc.with_ymd_and_hms(2026, 11, 9, 20, 40, 0).unwrap(),
        error: Some(PIG_ERR.into()),
        attempts: 2,
        holders: Vec::new(),
        balance_recovery: None,
    };
    arb::core::manual_rows::alert_record(&a, Decimal::ZERO, "USDT")
}

fn install() {
    alert_card::install(|id| (id == ID).then(|| arb::core::deal_card::card(&pig())));
}

/// Строки карточки сразу после «Сделка: <id>». Принимает: текст. Ошибок нет.
fn has_card(t: &str) {
    assert!(t.contains(&format!("Сделка: {ID}\nМонета: PIG")), "{t}");
    assert!(t.contains("Путь: MEXC → DEX\n"), "{t}");
    assert!(t.contains("Где сейчас: монета: 7065220091 PIG на DEX"), "{t}");
}

#[test]
fn card_screen_has_coin_path_now() {
    install();
    let r = record("a1");
    let s = arb::notify::ctl::card::card(&[&r], 0, &r.key);
    println!("{}", s.text);
    assert!(s.text.starts_with("Проблемная сделка 1 из 1"), "{}", s.text);
    has_card(&s.text);
}

#[test]
fn batch_has_card_or_falls_back_whole() {
    install();
    let (t, _) = batch_message_for(&[&record("a1"), &record("a2")], "Пачка", false);
    assert_eq!(t.matches("Путь: MEXC → DEX").count(), 2, "{t}");
    has_card(&t);
    // Растим пачку, пока с карточками не перестанет влезать: тогда карточек нет ни у одной записи.
    let mut recs = vec![record("a0")];
    loop {
        let refs: Vec<&ManualRecord> = recs.iter().collect();
        let (t, _) = batch_message_for(&refs, "Пачка", false);
        if !t.contains("Путь: ") {
            assert!(!t.contains("Где сейчас: "), "{t}");
            assert_eq!(t.matches(&format!("Сделка: {ID}")).count(), recs.len());
            break;
        }
        assert!(fits(&t), "с карточками — только в пределе");
        recs.push(record(&format!("a{}", recs.len())));
    }
}

/// Перенос 527: у сделки цикла DEX ↔ DEX покупка и продажа на одной площадке DEX, переводов нет — путь из одной
/// площадки, без «(план)» у закрытой сделки.
#[test]
fn cycle_deal_path_is_one_dex() {
    let mut x = pig();
    x.direction.buy_on = v("bsc_dex");
    x.direction.sell_on = v("bsc_dex");
    x.transfers.clear();
    x.qty = Decimal::ZERO;
    x.step = Step::Closed;
    let c = arb::core::deal_card::card(&x);
    assert_eq!(c.path, "DEX", "{c:?}");
    assert!(c.now.starts_with("монет нет"), "{c:?}");
}
