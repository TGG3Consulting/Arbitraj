//! Файл: core/fund_book_legacy_tests.rs
//! Что делает: тесты решения 523 на записанных данных — журнал живого бота 14.12.2026, сделка 20261214101152796SKYAI:
//! после TRADE→MAIN 341.37365742 USDT на KuCoin covered отказал («на счёте вывода 341.37365742, своё других записей
//! 500.81933003, резерв других сделок 0»). Фантом 500.81933003 — запись старого учёта kucoin_return_funding (импорт,
//! at = 0). Свой ключ «биржи» у теста — книга общая статическая.
//! Кто вызывает: cargo test.
//! От чего зависит: gateway/fund_book*.rs, gateway/fund_book_legacy.rs, usdt_return_funding.rs (step_of, Receipt).
//! Настройки: нет.

use rust_decimal::Decimal;

use super::usdt_return_funding::{step_of, Receipt, Stage};
use crate::gateway::fund_book::{self, Dest, Key, Step};
use crate::gateway::{fund_book_legacy as legacy, fund_book_withdraw};

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn key(relay: &str, venue: &str) -> Key {
    Key { relay: relay.into(), venue: venue.into(), ticker: "USDT".into() }
}

/// Фантом (Ready) и своя запись SKYAI: до правки (фантом считается) covered отказывает, после — проходит; фантом без
/// покрытия в others не входит и admit его не принимает.
#[test]
fn skyai_legacy_phantom_does_not_block_withdraw() {
    let venue = "kucoin-legacy-skyai";
    let free = dec("341.37365742");
    let phantom = key("legacy-owner", venue);
    let st = step_of(Stage::Ready(Receipt { amount: dec("500.81933003"), order_id: "legacy".into() }));
    assert!(legacy::is_legacy(&st));
    fund_book::set(&phantom, |_| Some(st.clone())).unwrap();
    let k = key("20261214101152796SKYAI", venue);
    let at = 1_765_706_000_000; // время записи книги — не 0
    fund_book::set(&k, |_| Some(Step::OnWithdrawAcc { amount: free, op_id: "trade->main".into(), at })).unwrap();
    assert!(!legacy::is_legacy(&fund_book::step(&k).unwrap().unwrap()));
    // До правки: фантом считается «своим других» — отказ, как в журнале.
    assert_eq!(fund_book::others(&k, Dest::WithdrawAcc).unwrap(), dec("500.81933003"));
    assert!(fund_book_withdraw::covered(&k, free, free).is_err());
    // Отказ перевёл запись в Unknown — вернуть OnWithdrawAcc для проверки после правки.
    fund_book::set(&k, |_| Some(Step::OnWithdrawAcc { amount: free, op_id: "trade->main".into(), at })).unwrap();
    // После правки: старт отмечает старые записи, проверка покрытия фантом не принимает.
    assert!(legacy::hold_legacy().unwrap().contains(&phantom));
    assert_eq!(fund_book::others(&k, Dest::WithdrawAcc).unwrap(), Decimal::ZERO);
    assert!(legacy::admit(&phantom, free, Decimal::ZERO).unwrap().is_some());
    assert!(legacy::excluded(&phantom));
    assert!(fund_book_withdraw::covered(&k, free, free).is_ok());
    // Второй случай — в том же тесте: hold_legacy отмечает всю общую книгу, параллельный тест снял бы приём.
    covered_legacy_record_is_admitted();
}

/// Старая запись, покрытая фактом (свободно ≥ своё других + сумма), принимается и снова защищается.
fn covered_legacy_record_is_admitted() {
    let venue = "kucoin-legacy-covered";
    let old = key("legacy-covered", venue);
    let st = step_of(Stage::InFlight(Some(Receipt { amount: dec("500.81933003"), order_id: "legacy".into() })));
    assert!(legacy::is_legacy(&st));
    fund_book::set(&old, |_| Some(st.clone())).unwrap();
    legacy::hold_legacy().unwrap();
    assert!(legacy::admit(&old, dec("500.81933003"), Decimal::ZERO).unwrap().is_none());
    assert!(!legacy::excluded(&old));
    let k = key("other-deal", venue);
    assert_eq!(fund_book::others(&k, Dest::WithdrawAcc).unwrap(), dec("500.81933003"));
}
