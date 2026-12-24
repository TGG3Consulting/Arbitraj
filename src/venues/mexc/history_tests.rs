//! Решение 624: хеш вывода MEXC и поиск вывода по номеру перевода. Записи: живой вывод MOEW 29.11.2026
//! (tests/data/base_circle_2026-11-29) и вид полей txId / transHash трёх выводов USDT на Ethereum из ответа 19–23.12.2026
//! (журнал живого бота). Хеши в том отчёте обрезаны многоточием: недостающие знаки — параметр теста (нули).
use super::*;
use crate::core::types::Asset;
use crate::venues::mexc::transfers::hash;
use serde_json::json;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Обрезанный хеш отчёта — до 64 знаков.
fn full(head: &str, tail: &str) -> String {
    let zeros = "0".repeat(64 - head.len() - tail.len());
    format!("0x{head}{zeros}{tail}")
}

fn req(relay: &str, ticker: &str, network: &str, amount: &str) -> WithdrawRequest {
    WithdrawRequest {
        venue: VenueId("mexc".into()),
        asset: Asset { chain: None, ticker: ticker.into(), contract: None },
        network: network.into(),
        address: String::new(),
        amount: d(amount),
        deal_id: relay.into(),
    }
}

/// Живая запись вывода MOEW в последнем состоянии (status 7).
fn moew() -> Value {
    let text = include_str!("../../../tests/data/base_circle_2026-11-29/mexc_withdraw_history_moew.json");
    let all: Value = serde_json::from_str(text).unwrap();
    all.as_array().unwrap().last().unwrap()["m"][0].clone()
}

#[test]
fn hash_is_clean_in_all_recorded_forms() {
    for (head, tail, n) in [("8834ec31", "9ac9", ":1"), ("df0a8799", "4fac", ""), ("34b9f1fe", "b7d", ":2"), ("acfcc836", "1a0f", ":4")] {
        let clean = full(head, tail);
        let mut rec = moew();
        rec["txId"] = json!(format!("{clean}{n}"));
        rec["transHash"] = json!(clean);
        let t = transfer_of(VenueId("mexc".into()), &rec, "id", TransferStatus::Sent).unwrap();
        assert_eq!(t.tx_hash.as_deref(), Some(clean.as_str()));
        // Такой хеш разбирает узел.
        assert!(clean.parse::<alloy_primitives::B256>().is_ok());
        rec["transHash"] = Value::Null;
        assert_eq!(hash(&rec), Some(clean));
    }
}

/// Вывод в обработке (status 3): txId и transHash — null; пустая строка и слово «null» — тоже не хеш, и при status 7.
#[test]
fn missing_hash_is_not_a_hash() {
    for status in [3, 7] {
        for none in [Value::Null, json!(""), json!("null")] {
            let mut rec = moew();
            (rec["status"], rec["txId"], rec["transHash"]) = (json!(status), none.clone(), none);
            assert_eq!(hash(&rec), None, "{rec}");
            let r = req("20261129181558589MOEW", "MOEW", "BASE", "774245.54");
            let t = of_rows(r.venue.clone(), &[rec], &r, 0).unwrap().unwrap();
            assert_eq!((t.tx_hash, t.status == TransferStatus::Sent), (None, status == 7));
        }
    }
    let mut rec = moew();
    let tx = rec["transHash"].take();
    rec["transHash"] = json!("null");
    assert_eq!(hash(&rec), tx.as_str().map(str::to_string));
}

#[test]
fn withdrawal_is_found_by_transfer_number() {
    let rows = vec![moew()];
    let found = |r: &WithdrawRequest| pick(&rows, r).unwrap().is_some();
    assert!(found(&req("20261129181558589MOEW", "MOEW", "BASE", "774245.54")));
    // Сумма записи без комиссии (100) — тоже этот вывод; прочее — нет.
    assert!(found(&req("20261129181558589MOEW", "MOEW", "BASE", "774345.54")));
    for other in [
        req("20261129181558589MOEWu", "MOEW", "BASE", "774245.54"),
        req("20261129181558589MOEW", "USDT", "BASE", "774245.54"),
        req("20261129181558589MOEW", "MOEW", "ETH", "774245.54"),
        req("20261129181558589MOEW", "MOEW", "BASE", "774245.5"),
        req("", "MOEW", "BASE", "774245.54"),
    ] {
        assert!(!found(&other), "{other:?}");
    }
}

#[test]
fn cut_number_two_payouts_and_rejected() {
    // Номер возврата живой сделки 20261223181127170COINDEPO длиннее 22 знаков: в withdrawOrderId он обрезан (числа — параметр).
    let row = |id: &str, status: i64| {
        let mut r = moew();
        for (k, v) in [("coin", "USDT"), ("netWork", "ETH"), ("amount", "44.07"), ("transactionFee", "1"), ("id", id)] {
            r[k] = json!(v);
        }
        r["withdrawOrderId"] = json!("w07979097020261223181127170COIND");
        r["status"] = json!(status);
        r
    };
    let r = req("20261223181127170COINDEPOu", "USDT", "ETH", "44.07");
    let id = |rows: &[Value]| pick(rows, &r).map(|x| x.map(|x| x["id"].as_str().unwrap().to_string()));
    assert_eq!(id(&[row("a", 7)]), Ok(Some("a".into())));
    assert_eq!(id(&[row("a", 8), row("b", 7)]), Ok(Some("b".into())));
    assert_eq!(id(&[row("a", 9)]), Ok(Some("a".into())));
    let two = [row("a", 7), row("b", 7)];
    assert_eq!(id(&two), Err(2));
    let e = of_rows(r.venue.clone(), &two, &r, 0).unwrap_err();
    assert_eq!(e.code, ErrorCode::NotApplicable, "дальше спрашивать незачем");
    assert_eq!(id(&[]), Ok(None));
}

#[test]
fn windows_keep_the_documented_limits() {
    let now = 1_798_100_000_000;
    assert!(windows(None, now).is_empty());
    assert!(windows(Some(now - 6 * DAY_MS), now).is_empty());
    let w = windows(Some(now - 20 * DAY_MS), now);
    assert_eq!((w[0].0, w.last().unwrap().1), (now - 21 * DAY_MS, now));
    assert!(w.iter().all(|(a, b)| b - a < WINDOW_MS) && w.windows(2).all(|p| p[1].0 == p[0].1 + 1));
    let old = windows(Some(now - 400 * DAY_MS), now);
    assert!(now - old[0].0 < DEPTH_MS);
}
