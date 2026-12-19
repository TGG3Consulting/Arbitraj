//! Файл: tests/qpause_581.rs
//! Что делает: решение 581, этап 1 (qpause/design.md рев. 2–3) — на записанных данных:
//! - Б, процент правила от НАШЕГО расчёта (over_ours): пример владельца 19.12 (наш 100, квотер 108 — +8 %), наш 0 —
//!   процента нет (Р2-Н1: пауза, без деления на ноль); живой случай 261 от 05.11 (tests/bsc_dex_quoter_261.rs) в
//!   обратную сторону — «квотер выше на 0,164 %»;
//! - Б, запрет видов (T7) — tests/qpause_581_deny.rs;
//! - Г1 (T8): пул вида «каждым блоком» — пара RouterLedger SashimiSwap записи 580 (блок 26 494 988): «чтение отстаёт»
//!   по synced_block при H − synced > допуска, без записи при ≤, состояние не сравнивается; событийный пул (AAVE V3
//!   записи 2026-10-25) — прежнее сравнение состояний (равны — записи нет при любом отставании);
//! - Б, вторая сумма — наибольший вход не больше ½ первого;
//! - автомат стороны (T9, чистая часть): посеянный флаг паузы + пауза — без алерта; пауза → «в нашу сторону» — снятие;
//!   вход в F не из паузы — одна запись журнала; ключ отметки K — по токену входа; данные записи — source (Г2).
//!
//! Ждут записи сервера (qpause/server-prompt.md): T1–T5 (Bancor rateByPath до wei, хорда, proven, input_for,
//! переполнение), T6 (разбор 369 пауз).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/router_ledger_common, tests/depth_common, tests/native_common,
//! arb::venues::bsc_dex::check::{quoter_favour, quoter_pause, quoter_pause_text, quoter_known, quoter_compare}.

mod depth_common;
mod native_common;
mod router_ledger_common;

use std::str::FromStr;

use alloy_primitives::U256;
use rust_decimal::Decimal;

use arb::core::types::Side;
use arb::venues::bsc_dex::check::quoter_compare::Nums;
use arb::venues::bsc_dex::check::quoter_favour::{FAVOUR, over_ours, second_input};
use arb::venues::bsc_dex::check::quoter_known::key;
use arb::venues::bsc_dex::check::quoter_memory_note::{Note, note as memory_note};
use arb::venues::bsc_dex::check::quoter_pause::{Change, apply, text};
use arb::venues::bsc_dex::check::quoter_pause_text::{data, note};
use arb::venues::bsc_dex::check::quoter_sides::QuoterSides;
use arb::venues::bsc_dex::check::quoter_verify::Verdict;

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
fn memory_per_block_kind_is_judged_by_reading_lag() {
    let reg = rl::registry();
    let mem = rl::entry(&reg, rl::pool(&reg, rl::UNI_WETH), "v2_router_ledger_v5");
    let s = mem.synced_block;
    // Вид «каждым блоком» (RouterLedger, pools/per_block.rs needs): отставание чтения больше допуска — «Чтение».
    let lag = 3;
    match memory_note(&mem, &mem, s + lag + 1, lag) {
        Some(Note::Reading(t)) => assert!(t.contains("чтение каждым блоком отстаёт") && t.contains(&s.to_string())),
        other => panic!("ждали «чтение отстаёт»: {other:?}"),
    }
    // Не больше допуска — записи нет.
    assert_eq!(memory_note(&mem, &mem, s + lag, lag), None);
    // Событийный пул (AAVE V3): состояния равны — записи нет при любом отставании (прежнее правило 261).
    let (aave, _, _) = depth_common::aave_v3(&depth_common::rec());
    assert_eq!(memory_note(&aave, &aave, aave.synced_block + 1000, 0), None);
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
    // Н3: «не сверено (блок)» отметку F не снимает — повторной записи входа нет.
    assert_eq!(apply(&mut o, Side::Sell, &Verdict::NoBlock("узел".into())), None);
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
