//! Файл: core/withdraw_recovery/proof_tests.rs
//! Что делает: правило «монеты сделки на месте» (решение 695, proof.rs) — таблица случаев. CAT — на записанных балансах BingX
//! (tests/data/bingx/cat_*), GLMR — количество из решения 515, AVAX — по хронологии владельца (сырых ответов нет).
//! Кто вызывает: cargo test. От чего зависит: proof.rs, money.rs, venues/bingx/all_balances_parse.rs (разбор записей).

use rust_decimal::Decimal;

use super::money::Money;
use super::proof::{Facts, Verdict, judge};
use crate::core::types::VenueId;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Факты: количество, свободно на Spot и Funding; шаг пары 0,01.
fn facts(qty: &str, spot: &str, funding: &str) -> Facts {
    let money = Money { spot: d(spot), funding: d(funding), ..Money::default() };
    Facts { money, qty: d(qty), step: Some(d("0.01")), ..Facts::default() }
}

const AVAX: &str = "346.7529";
const GLMR: &str = "1870.128";
const CAT: &str = "10303207.648820000004";

/// AVAX, по хронологии владельца: 11:50:52 — всё заморожено, 11:53:06 — на Spot.
#[test]
fn avax_waits_while_frozen_and_goes_on_spot() {
    let mut f = facts(AVAX, "0", "0");
    f.money.funding_locked = d(AVAX);
    assert_eq!(judge(&f), Verdict::Wait);
    assert_eq!(judge(&facts(AVAX, AVAX, "0")), Verdict::Go);
}

/// CAT на записанных ответах: на обоих счетах пыль против 10 303 207 — не нашли. Хвост 10⁻¹² в количестве закрывает допуск.
#[test]
fn recorded_cat_dust_is_not_the_deal() {
    use crate::venues::bingx::all_balances_parse::{funding_balances, spot_balances};
    let v = VenueId("bingx".into());
    let cat = |rows: Vec<crate::core::types::Balance>| rows.into_iter().find(|r| r.asset == "CAT").map_or(Decimal::ZERO, |r| r.free);
    let json = |s: &str| serde_json::from_str(s).unwrap();
    let now = (
        include_str!("../../../tests/data/bingx/cat_spot_live_2026-12-04.json"),
        include_str!("../../../tests/data/bingx/cat_funding_empty_live.json"),
    );
    let then = (
        include_str!("../../../tests/data/bingx/cat_spot_at_funding_capture.json"),
        include_str!("../../../tests/data/bingx/cat_funding_data_2026-12-04.json"),
    );
    for (spot, fund) in [now, then] {
        let mut f = facts(CAT, "0", "0");
        f.money.spot = cat(spot_balances(&v, &json(spot)).unwrap());
        f.money.funding = cat(funding_balances(&v, &json(fund)).unwrap());
        assert!(f.money.spot + f.money.funding < Decimal::ONE);
        assert_eq!(judge(&f), Verdict::Wait);
    }
    assert_eq!(judge(&facts(CAT, "10303207.64882", "0")), Verdict::Go);
}

/// Две равные сделки: монеты обеих — одного перевода хватает на двоих; монет на одну — ни одной; вторая закрыта — наша проходит.
#[test]
fn equal_deals_never_take_each_other() {
    let two = |spot, funding| Facts { others: d(GLMR), ..facts(GLMR, spot, funding) };
    assert_eq!(judge(&two(GLMR, GLMR)), Verdict::Move(d(GLMR)));
    assert_eq!(judge(&two("0", "3740.256")), Verdict::Move(d("3740.256")));
    assert_eq!(judge(&two("3740.256", "0")), Verdict::Go);
    assert_eq!(judge(&two(GLMR, "0")), Verdict::Wait);
    assert_eq!(judge(&two("0", GLMR)), Verdict::Wait);
    assert_eq!(judge(&facts(GLMR, "0", GLMR)), Verdict::Move(d(GLMR)));
}

/// Уезжающая сделка, хеша вывода у которой ещё нет, занимает своё; ждём кого-то — ждём при любом остатке.
#[test]
fn leaving_and_unproven_neighbours() {
    let leaving = |spot, funding| Facts { leaving: d("5"), ..facts("10", spot, funding) };
    assert_eq!(judge(&leaving("10", "0")), Verdict::Wait);
    assert_eq!(judge(&leaving("5", "10")), Verdict::Move(d("10")));
    assert_eq!(judge(&leaving("15", "0")), Verdict::Go);
    let blocked = Facts { wait: vec!["X".into()], ..facts("10", "1000", "1000") };
    assert_eq!(judge(&blocked), Verdict::Wait);
}

/// Своих на Spot хватает — старые монеты владельца с Funding не трогаются; лежат рядом на Spot — тоже идём.
#[test]
fn spare_coins_change_nothing() {
    assert_eq!(judge(&facts("10", "10", "500")), Verdict::Go);
    assert_eq!(judge(&facts("10", "510", "0")), Verdict::Go);
}

/// Часть продана рукой: не хватает шага и больше — ждём; меньше шага — остаток, который биржа не продаёт. Пары нет — допуска нет.
#[test]
fn the_tolerance_is_below_one_step() {
    assert_eq!(judge(&facts("10", "9.99", "0")), Verdict::Wait);
    assert_eq!(judge(&facts("10", "9.991", "0")), Verdict::Go);
    assert_eq!(judge(&Facts { step: None, ..facts("10", "9.991", "0") }), Verdict::Wait);
    // Недостаёт шага на Spot, а на Funding чуть меньше недостающего — переводится то, что есть.
    assert_eq!(judge(&facts("10", "4", "5.995")), Verdict::Move(d("5.995")));
    assert_eq!(judge(&facts("0", "10", "0")), Verdict::Wait, "сделка без монет");
}

/// Карточка: числа точные и целиком помещаются в 160 знаков экрана даже у CAT; нехватка в один шаг видна.
#[test]
fn the_card_shows_exact_numbers() {
    use super::text::card;
    use crate::core::types::{Asset, Direction};
    let deal = |ticker: &str, qty: &str| {
        let coin = Asset { chain: None, ticker: ticker.into(), contract: None };
        let way = Direction { asset: coin, buy_on: VenueId("bingx".into()), sell_on: VenueId("bsc_dex".into()), buy_cash: crate::core::types::Cash::Base, sell_cash: crate::core::types::Cash::Base };
        let mut x = crate::core::deal::Deal::new("695".into(), way, serde_json::Value::Null, Decimal::ZERO);
        x.qty = d(qty);
        x
    };
    let text = card(&deal("CAT", CAT), &facts(CAT, "0.00906027", "0.00788027"), false);
    assert!(text.contains("Нужно 10303207.648820000004 CAT, не хватает 10303207.631879460004. Spot 0.00906027; Funding 0.00788027;"), "{text}");
    assert_eq!(crate::notify::reason::short(&text), text);
    let text = card(&deal("AVAX", AVAX), &facts(AVAX, "346.7429", "0"), false);
    assert!(text.contains("Нужно 346.7529 AVAX, не хватает 0.01. Spot 346.7429;"), "{text}");
    let text = card(&deal("AVAX", AVAX), &facts(AVAX, AVAX, "0"), false);
    assert!(!text.contains("не хватает"), "{text}");
}
