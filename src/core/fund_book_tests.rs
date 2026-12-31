//! Файл: core/fund_book_tests.rs
//! Что делает: тесты решения 577 (книга денег сделки) на записанных данных: SQR (журнал бота 12.12.2026, сделка
//! 20261212074249026SQR — строки перечислены в tests/data/fund_book_sqr_2026-12-12/README.md) и квитанция KuCoin
//! прежнего учёта (6b1300fa…, 885.24062089 USDT — ward-тесты cash_return_funding.rs, перенос T6). Книга — общая
//! статическая: у каждого теста свои ключи.
//! Кто вызывает: cargo test.
//! От чего зависит: gateway/fund_book*.rs, cash_return_funding.rs (step_of), fund_book_core.rs (part_ready).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::gateway::fund_book::{self, Dest, Key, Sent, Step};
use crate::gateway::{fund_book_queue, fund_book_withdraw};

/// Ключ теста: своя «биржа» у каждого теста — тесты идут параллельно над общей книгой, а «своё других» считается по
/// бирже и монете (иначе записи соседних тестов честно мешали бы защите чужих денег).
fn key(relay: &str) -> Key {
    Key { relay: relay.into(), venue: format!("kucoin-{relay}"), ticker: "USDT".into() }
}

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Запрос вывода SQR (KuCoin → Gate, USDT; сеть и адрес в журнале не записаны — пусто).
fn req(amount: Decimal) -> crate::core::types::WithdrawRequest {
    crate::core::types::WithdrawRequest {
        venue: crate::core::types::VenueId("kucoin".into()),
        asset: crate::core::types::Asset { chain: None, ticker: "USDT".into(), contract: None },
        network: String::new(),
        address: String::new(),
        amount,
        deal_id: "20261212074249026SQR".into(),
    }
}

fn sent(asked: Decimal, dest: Dest) -> Sent {
    Sent { asked, client_id: String::new(), at: 0, from: "TRADE".into(), to: "MAIN".into(), dest }
}

/// T1/T2 SQR: перевод TRADE → MAIN 794.49074128 (orderId 6b1cff2e…, журнал 08:00:46) прошёл, вывод отклонён 115008 —
/// деньги части остаются OnWithdrawAcc; повтор («Перегнать», transfer_locked) не переводит второй раз (need = 0) и
/// выводит ровно свою сумму; пыль 0.0686 на MAIN не засчитывается и не берётся.
#[test]
fn sqr_refused_withdraw_keeps_staged_money_and_retry_only_withdraws() {
    let k = key("20261212074249026SQR");
    let amount = dec("794.49074128");
    let g = fund_book::begin_move(&k, sent(amount, Dest::WithdrawAcc)).unwrap();
    assert!(g.moved("6b1cff2e").unwrap());
    let w = fund_book_withdraw::begin(&k, "w123456789SQR", &req(amount)).unwrap();
    fund_book_withdraw::refused(w);
    assert!(matches!(fund_book::step(&k).unwrap(), Some(Step::OnWithdrawAcc { .. })));
    let own = fund_book_withdraw::own(&k).unwrap();
    assert_eq!(own, amount);
    assert_eq!(amount - own, Decimal::ZERO, "повтор — без второго перевода");
    // На MAIN своё + пыль 0.0686: свои на месте, вывод — ровно своя сумма.
    assert!(fund_book_withdraw::covered(&k, own, amount + dec("0.0686")).is_ok());
    let ready = super::fund_book_core::part_ready(&k.relay, &crate::core::types::VenueId(k.venue.clone()), "USDT", amount);
    assert_eq!(ready.unwrap(), Some(amount));
    let w = fund_book_withdraw::begin(&k, "w223456789SQR", &req(amount)).unwrap();
    fund_book_withdraw::accepted(w);
    assert_eq!(fund_book::step(&k).unwrap(), Some(Step::Done));
}

/// Б1: метка вывода и запрос — в книге до POST (сверка по точной метке после перезапуска), снимок переживает JSON.
#[test]
fn withdrawing_keeps_label_and_request_for_restart() {
    let k = key("b1-label-SQR");
    let amount = dec("794.49074128");
    fund_book::begin_move(&k, sent(amount, Dest::WithdrawAcc)).unwrap().moved("6b1cff2e").unwrap();
    let g = fund_book_withdraw::begin(&k, "w123456789SQR", &req(amount)).unwrap();
    let step = fund_book::step(&k).unwrap().unwrap();
    let back: Step = serde_json::from_str(&serde_json::to_string(&step).unwrap()).unwrap();
    let Step::Withdrawing { wid_key, req: Some(r), .. } = back else {
        panic!("ожидался Withdrawing с запросом");
    };
    assert_eq!(wid_key, "w123456789SQR");
    assert_eq!(r["deal_id"], "20261212074249026SQR");
    fund_book_withdraw::accepted(g);
}

/// T7: две записи на MAIN; деньги одной увели (человек вернул MAIN → TRADE) — вторая чужие не выводит: Unknown.
#[test]
fn two_records_on_main_protect_each_other() {
    let a = key("t7-A-SQR");
    let b = Key { relay: "t7-B-SQR".into(), ..a.clone() };
    let amount = dec("794.49074128");
    for k in [&a, &b] {
        let g = fund_book::begin_move(k, sent(amount, Dest::WithdrawAcc)).unwrap();
        g.moved("6b1cff2e").unwrap();
    }
    // На MAIN осталась сумма одной записи: A не может взять деньги B.
    assert!(fund_book_withdraw::covered(&a, amount, amount).is_err());
    assert!(matches!(fund_book::step(&a).unwrap(), Some(Step::Unknown { .. })));
    assert!(fund_book::begin_move(&a, sent(amount, Dest::WithdrawAcc)).is_err(), "Unknown — единственный владелец");
    fund_book::set(&b, |_| Some(Step::Done)).unwrap();
}

/// T5: страж брошен без итога (отмена future) — «операция прервана», вечного Moving нет.
#[test]
fn dropped_guard_marks_unknown() {
    let k = key("t5-drop-SQR");
    drop(fund_book::begin_move(&k, sent(dec("794.42209821"), Dest::WithdrawAcc)).unwrap());
    let Some(Step::Unknown { why, last }) = fund_book::step(&k).unwrap() else {
        panic!("ожидался Unknown");
    };
    assert_eq!(why, "операция прервана");
    assert!(matches!(*last, Step::Moving { .. }));
}

/// Решение 577: определённый отказ перевода — шаг снят (без прежнего — Done), повтор — новой операцией (решение 413).
#[test]
fn refused_move_is_removed_before_next_begin() {
    let k = key("t8-refused-SQR");
    let g = fund_book::begin_move(&k, sent(dec("794.49074128"), Dest::TradingAcc)).unwrap();
    g.refused().unwrap();
    assert_eq!(fund_book::step(&k).unwrap(), Some(Step::Done));
    let g = fund_book::begin_move(&k, sent(dec("794.42209821"), Dest::TradingAcc)).unwrap();
    g.moved("6b1cfb3c7c2aa50007e68328").unwrap();
    assert_eq!(fund_book::owned(&k).unwrap(), dec("794.42209821"), "в книге — сумма второго запроса");
}

/// T4: очередь писателя — опоздавший снимок (меньший ver) не вытесняет новый; Done — снимок, не удаление. Очередь одна на процесс: соседний тест мог забрать её между
/// двумя записями, и тогда проверка ничего не говорит — повтор. Вытеснил бы старый новый — не вышло бы ни разу.
#[test]
fn late_snapshot_never_replaces_newer() {
    let k = key("t4-queue-SQR");
    let kept = || {
        fund_book_queue::push(k.clone(), fund_book::Snap { ver: u64::MAX - 1, step: Step::Done });
        fund_book_queue::push(k.clone(), fund_book::Snap { ver: u64::MAX - 2, step: Step::Moving { sent: sent(dec("1"), Dest::WithdrawAcc), prev: None } });
        fund_book_queue::take().get(&k).map(|s| s.step.clone()) == Some(Step::Done)
    };
    assert!((0..100).any(|_| kept()));
}

/// T6 (перенос ward-тестов cash_return_funding.rs): записанная квитанция KuCoin 6b1300fa9b6a9b0007b5b7e4 на
/// 885.24062089 USDT — Ready → OnWithdrawAcc (переживает отказ вывода), InFlight → Unknown (вывод мог уйти — стоп).
#[test]
fn legacy_rows_import_as_book_steps() {
    use super::cash_return_funding::{Receipt, Stage, step_of};
    let r = || Receipt { amount: Decimal::new(88_524_062_089, 8), order_id: "6b1300fa9b6a9b0007b5b7e4".into() };
    let Step::OnWithdrawAcc { amount, op_id, .. } = step_of(Stage::Ready(r())) else {
        panic!("Ready — деньги на счёте вывода");
    };
    assert_eq!((amount, op_id.as_str()), (Decimal::new(88_524_062_089, 8), "6b1300fa9b6a9b0007b5b7e4"));
    let unknown = step_of(Stage::InFlight(Some(r())));
    assert!(unknown.busy(), "InFlight блокирует движение денег");
    let k = key("t6-legacy-SQR");
    fund_book::set(&k, |_| Some(unknown.clone())).unwrap();
    let v = crate::core::types::VenueId(k.venue.clone());
    assert!(super::fund_book_core::part_ready(&k.relay, &v, "USDT", amount).is_err());
}

/// Ключ записи: разбор id обратно (экран и Telegram передают id).
#[test]
fn key_id_round_trip() {
    let k = Key { relay: "20261212074249026SQR:in".into(), venue: "kucoin".into(), ticker: "USDT".into() };
    assert_eq!(Key::parse(&k.id()), Some(k));
}
