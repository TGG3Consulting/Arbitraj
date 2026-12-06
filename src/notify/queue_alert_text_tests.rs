//! Файл: notify/queue_alert_text_tests.rs
//! Что делает: тесты текста алерта застревания (notify/queue_alert_text.rs) — все виды попытки и все исходы — на записи
//! инцидента 04.12.2026 (tests/data/bsc_queue_incident_2026-12-04/txs.jsonl): nonce 5473, отмена 0x857881d9… по
//! 140 492 800 wei вошла в блок 137460756; цены отмен nonce 5473 — 112 000 000 / 125 440 000 / 140 492 800 wei.
//! Кто вызывает: cargo test.
//! От чего зависит: notify/queue_alert_text.rs.

use alloy_primitives::{B256, U256};
use rust_decimal::Decimal;
use std::str::FromStr;

use super::*;
use crate::core::types::{GasShort, Stall};

const CANCEL: &str = "0x857881d937c15a8ef883daea1c5bc60e2b396ce7285aaad21765d8ea5466adab";

fn stall(attempt: AttemptKind, no: u32, gwei: &str) -> Stall {
    Stall {
        since: "2026-12-04T22:40:31.649389603Z".parse().unwrap(),
        nonce: 5473,
        op: "продажа EDEN".into(),
        attempt_no: no,
        attempt,
        gwei: Decimal::from_str(gwei).unwrap(),
        block: 137460756,
        gas_short: None,
        ask: None,
    }
}

fn res(by: ResolvedBy) -> Resolved {
    Resolved {
        by,
        by_who: None,
        hash: Some(CANCEL.parse::<B256>().unwrap()),
        landed_no: Some(3),
        landed_gwei: Some(Decimal::from_str("0.1404928").unwrap()),
        op: "продажа EDEN".into(),
        nonce: 5473,
        block: Some(137460756),
        attempt_no: 3,
        after_s: 20,
    }
}

#[test]
fn durations() {
    assert_eq!(dur(20), "0м 20с");
    assert_eq!(dur(125), "2м 5с");
    assert_eq!(dur(3725), "1ч 2м");
}

#[test]
fn stall_tails() {
    let s = stall(AttemptKind::Original, 0, "0.112");
    assert_eq!(
        stall_tail(&s, "BNB"),
        "бот ждёт: подана только исходная по 0.11 gwei (nonce 5473)"
    );
    let s = stall(AttemptKind::Replace, 2, "0.12544");
    assert_eq!(
        stall_tail(&s, "BNB"),
        "бот подаёт замещение по 0.13 gwei (nonce 5473, попытка 2)"
    );
    let mut s = stall(AttemptKind::Cancel, 3, "0.1404928");
    assert_eq!(
        stall_tail(&s, "BNB"),
        "бот подаёт отмену по 0.14 gwei (nonce 5473, попытка 3)"
    );
    // Нехватка газа: нужно 140 492 800 × 21 000 (gasUsed квитанции 0x857881d9…), есть — половина (чистая проверка текста).
    let need = U256::from(140_492_800u64 * 21_000);
    s.gas_short = Some(GasShort {
        have_wei: need / U256::from(2),
        need_wei: need,
        nonce: 5473,
        for_attempt: AttemptKind::Cancel,
    });
    assert_eq!(
        stall_tail(&s, "BNB"),
        "подать отмену нечем — нет BNB (на кошельке 0.0000014751744 BNB, нужно 0.0000029503488 BNB; «Купить газ» — в чате «Неудачные»)"
    );
    assert_eq!(
        stall_line(
            "Основной",
            &stall(AttemptKind::Cancel, 3, "0.1404928"),
            20,
            "BNB"
        ),
        "🔴 кошелёк Основной: продажа EDEN не входит уже 0м 20с, бот подаёт отмену по 0.14 gwei (nonce 5473, попытка 3)"
    );
}

#[test]
fn resolved_lines() {
    let n = "Основной";
    assert_eq!(
        resolved_line(n, &res(ResolvedBy::Original)),
        "🟢 кошелёк Основной: продажа EDEN — разрешилось за 0м 20с, вошла исходная транзакция по 0.14 gwei (блок 137460756)"
    );
    assert_eq!(
        resolved_line(n, &res(ResolvedBy::Replace)),
        "🟢 кошелёк Основной: продажа EDEN — разрешилось за 0м 20с, вошло замещение №3 по 0.14 gwei (блок 137460756), подано попыток: 3"
    );
    assert!(resolved_line(n, &res(ResolvedBy::Cancel)).ends_with("вошла отмена по 0.14 gwei (блок 137460756); монета осталась на кошельке — режим застрявшей монеты"));
    let mut f = res(ResolvedBy::Foreign);
    f.landed_no = None;
    f.landed_gwei = None;
    assert_eq!(
        resolved_line(n, &f),
        format!(
            "🟢 кошелёк Основной: nonce 5473 занят транзакцией {CANCEL}, разобрать её не удалось (блок 137460756), через 0м 20с; продажа EDEN — проверьте кошелёк и карточку сделки"
        )
    );
    let mut m = res(ResolvedBy::Manual);
    m.by_who = Some("Telegram".into());
    assert_eq!(
        resolved_line(n, &m),
        "🟢 кошелёк Основной: очередь снята вручную (Telegram) через 0м 20с; судьба продажа EDEN — по карточке сделки"
    );
    // Поле None выпадает со скобками.
    m.by_who = None;
    assert!(resolved_line(n, &m).contains("очередь снята вручную через"));
    assert_eq!(red_head(1), "🔴 Очередь кошелька занята");
    assert_eq!(red_head(3), "🔴 Очереди кошельков заняты: 3");
    assert_eq!(green_head(2), "🟢 Очереди кошельков свободны: 2");
}
