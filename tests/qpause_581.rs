//! Файл: tests/qpause_581.rs
//! Что делает: решение 581, этап 1 (qpause/design.md рев. 2–3) — на записанных данных:
//! - Б, процент правила от НАШЕГО расчёта (over_ours): пример владельца 19.12 (наш 100, квотер 108 — +8 %), наш 0 —
//!   процента нет (Р2-Н1: пауза, без деления на ноль); живой случай 261 от 05.11 (tests/bsc_dex_quoter_261.rs) в
//!   обратную сторону — «квотер выше на 0,164 %»;
//! - Б, запрет видов (deny, T7): запись SashimiSwap решения 580 (блок 26 494 988,
//!   tests/data/first_run_dex_2026-11-26/sashimi_ethereum_registry.json.gz) — RouterLedger; запись Temple Ethereum
//!   (temple_registry_ethereum.json, тот же блок); виды TopazCl, LLAMMA (Р3-Б1), DODO, V2-форк без роутера на той же
//!   записи; виртуальный квотер; налоги — живой случай FLOKI 04.11 (0,3 % при допуске 0,1 % — запрет; tests/
//!   bsc_dex_pool_taxes.rs), не измерены — запрет, 0 — правило допускает (пул AAVE V3 записи 2026-10-25);
//! - Б, вторая сумма — наибольший вход не больше ½ первого;
//! - автомат стороны (T9, чистая часть): посеянный флаг паузы + пауза — без алерта; пауза → «в нашу сторону» — снятие;
//!   вход в F не из паузы — одна запись журнала; ключ отметки K — по токену входа; данные записи — source (Г2).
//!
//! Ждут записи сервера (qpause/server-prompt.md): T1–T5 (Bancor rateByPath до wei, хорда, proven, input_for,
//! переполнение), T6 (разбор 369 пауз), T8 (memory «чтение отстаёт» на записи Bancor).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/router_ledger_common, tests/depth_common, tests/native_common,
//! arb::venues::bsc_dex::check::{quoter_favour, quoter_pause, quoter_pause_text, quoter_known, quoter_compare}.

mod depth_common;
mod native_common;
mod router_ledger_common;

use std::str::FromStr;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::types::{PoolState, Side, TempleState};
use arb::venues::bsc_dex::check::quoter_compare::Nums;
use arb::venues::bsc_dex::check::quoter_favour::{FAVOUR, deny, over_ours, second_input};
use arb::venues::bsc_dex::check::quoter_known::key;
use arb::venues::bsc_dex::check::quoter_pause::{Change, apply, text};
use arb::venues::bsc_dex::check::quoter_pause_text::{data, note};
use arb::venues::bsc_dex::check::quoter_sides::QuoterSides;
use arb::venues::bsc_dex::check::quoter_verify::Verdict;
use arb::venues::bsc_dex::check::state::PoolTaxes;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::registry::Entry;

use router_ledger_common as rl;

/// Живой случай 261 (05.11, tests/bsc_dex_quoter_261.rs): расчёт и квотер, USDT 18 знаков.
const LOCAL_261: &str = "42559024903490846447";
const REMOTE_261: &str = "42489232805231828113";

fn u(s: &str) -> U256 {
    U256::from_str(s).unwrap()
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Налоги пула (форма check/state.rs PoolTaxes).
fn taxes(buy: &str, sell: Option<&str>, transfer: &str) -> PoolTaxes {
    PoolTaxes {
        one_share_only: false,
        buy_pct: d(buy),
        sell_pct: sell.map(d),
        transfer_pct: d(transfer),
    }
}

#[test]
fn over_ours_is_percent_of_our_calculation_and_zero_is_not_divided() {
    // Пример владельца 19.12: наш 100, квотер 108 — это 8 %.
    assert_eq!(over_ours(U256::from(100u8), U256::from(108u8)), Some(d("8")));
    // Р2-Н1: наш 0 — процента нет (пауза), без паники.
    assert_eq!(over_ours(U256::ZERO, U256::from(108u8)), None);
    // Живой случай 261 в обратную сторону: квотер выше нашего на ≈ 0,1643 % от нашего.
    let o = over_ours(u(REMOTE_261), u(LOCAL_261)).unwrap();
    assert_eq!(o.round_dp(4), d("0.1643"));
    // Квотер ниже — отрицательный процент (правило не входит: только remote > local).
    assert!(over_ours(u(LOCAL_261), u(REMOTE_261)).unwrap() < Decimal::ZERO);
}

#[test]
fn deny_on_recorded_pools() {
    let reg = rl::registry();
    let ledger = rl::entry(&reg, rl::pool(&reg, rl::UNI_WETH), "v2_router_ledger_v5");
    let zero = taxes("0", Some("0"), "0");
    let limit = d("0.1");
    let why = |e: &Entry, t: Option<&PoolTaxes>, s: Side, v: bool| deny(e, t, s, limit, v);
    // Решение 580: выплата из кассы роутера.
    assert!(why(&ledger, Some(&zero), Side::Buy, false).unwrap().contains("580"));
    // Виды на той же записи: TopazCl, LLAMMA (Р3-Б1), DODO, V2-форк без роутера.
    for (kind, word) in [
        ("topaz_cl", "TopazCl"),
        ("llamma_lending", "LLAMMA"),
        ("dodo_dvm", "DODO"),
        ("v2_fork_executor", "V2-форк"),
    ] {
        let mut e = ledger.clone();
        e.family = families::make("t581", kind).unwrap();
        let w = why(&e, Some(&zero), Side::Sell, false).unwrap();
        assert!(w.contains(word), "{kind}: {w}");
    }
    // Temple: касса роутера на несколько пар — запись Ethereum на блоке 26 494 988.
    let j: Value = serde_json::from_str(include_str!(
        "data/first_run_dex_2026-11-26/temple_registry_ethereum.json"
    ))
    .unwrap();
    let a = |s: &str| j[s].as_str().unwrap().parse::<Address>().unwrap();
    let n = |v: &Value| v.as_str().unwrap().parse::<U256>().unwrap();
    let two = |s: &str| [n(&j[s][0]), n(&j[s][1])];
    let (plain, _, _) = depth_common::aave_v3(&depth_common::rec());
    let mut temple = plain.clone();
    temple.family = families::make("t581", "temple").unwrap();
    temple.pool.state = PoolState::Temple(Box::new(TempleState {
        pair: a("pair"),
        router: a("router"),
        temple: a("temple"),
        stable: a("stable"),
        defend: a("defend"),
        reserves: two("reserves"),
        balances: two("balances"),
        ratio: Some(two("ratio")),
        defense_balance: n(&j["defense_balance"]),
        amm_authorized: true,
    }));
    assert!(why(&temple, Some(&zero), Side::Buy, false).unwrap().contains("Temple"));
    // Пул AAVE V3 (запись 2026-10-25): без запрета при налогах 0; виртуальный квотер — запрет.
    assert_eq!(why(&plain, Some(&zero), Side::Buy, false), None);
    assert!(why(&plain, Some(&zero), Side::Buy, true).unwrap().contains("виртуальный"));
    // Налоги: не измерены, продажа не измерена, FLOKI 04.11 0,3 % при допуске 0,1 % — запрет; перевод выше — запрет.
    assert!(why(&plain, None, Side::Buy, false).unwrap().contains("не измерены"));
    let floki = taxes("0", Some("0.3"), "0");
    assert!(why(&plain, Some(&taxes("0", None, "0")), Side::Sell, false).is_some());
    assert!(why(&plain, Some(&floki), Side::Sell, false).is_some());
    assert_eq!(why(&plain, Some(&floki), Side::Buy, false), None);
    assert!(why(&plain, Some(&taxes("0", Some("0"), "0.3")), Side::Buy, false).is_some());
}

#[test]
fn second_sum_is_largest_input_not_above_half() {
    let first = u(LOCAL_261);
    let half = first / U256::from(2u8);
    let inputs = [first, half + U256::ONE, half, half - U256::ONE, U256::ZERO];
    assert_eq!(second_input(first, &inputs), Some(half));
    assert_eq!(second_input(first, &[first, half + U256::ONE]), None);
}

#[test]
fn favour_automaton_seed_resume_and_journal() {
    let (e, _, _) = depth_common::aave_v3(&depth_common::rec());
    let n = Nums {
        local: u(REMOTE_261),
        remote: u(LOCAL_261),
        pct: d("0.1643"),
        limit: d("0.1"),
    };
    let fav = Verdict::Favour {
        block: 129914008,
        usd: d("500"),
        nums: n.clone(),
        second: u(REMOTE_261) / U256::from(2u8),
    };
    let pause = Verdict::Pause {
        why: "пауза".into(),
        block: 129914008,
        usd: d("500"),
        nums: Some(n),
    };
    // Посев K (check/quoter_known.rs seed): флаг паузы без итога; та же пауза — без нового алерта.
    let mut q = QuoterSides::default();
    q.set_paused(Side::Buy, true);
    assert_eq!(apply(&mut q, Side::Buy, &pause), None);
    // Пауза → «в нашу сторону» — снятие (одно событие), сторона прошла, заметка F.
    assert_eq!(apply(&mut q, Side::Buy, &fav), Some(Change::Resumed));
    assert!(!q.paused(Side::Buy) && q.buy == Some(Ok(())));
    assert!(q.buy_note.as_deref().unwrap().starts_with(FAVOUR));
    assert_eq!(apply(&mut q, Side::Buy, &fav), None);
    // Не из паузы: вход в F — одна запись журнала; повтор — тишина; прошла — заметка снята.
    let mut o = QuoterSides::default();
    assert_eq!(apply(&mut o, Side::Sell, &fav), Some(Change::Favour));
    assert_eq!(apply(&mut o, Side::Sell, &fav), None);
    assert_eq!(apply(&mut o, Side::Sell, &Verdict::Ok { block: 1 }), None);
    assert!(o.sell_note.is_none());
    // Тексты и данные: «снята (в нашу сторону)», +X % от нашего; source в данных записи (Г2).
    let t = text(&e, Side::Buy, &fav, Change::Resumed, Some(18), "USDT");
    assert!(t.contains("Пауза снята") && t.contains(FAVOUR) && t.contains("+0.1643"), "{t}");
    assert!(note(&fav).unwrap().contains("+0.1643"));
    let j = data("universe", &e, Side::Sell, &fav);
    assert_eq!(j["source"], "universe");
    assert_eq!(j["token_in"], serde_json::json!(e.coin));
    assert_eq!(j["remote"], LOCAL_261);
    // Ключ отметки K — по токену входа: покупка — встречный токен, продажа — монета.
    assert!(key("market", &e, Side::Buy).ends_with(&e.usdt.to_string()));
    assert!(key("market", &e, Side::Sell).ends_with(&e.coin.to_string()));
    assert!(key("universe", &e, Side::Buy).starts_with("universe|"));
}
