//! Файл: tests/v2_fee_router_560/rule.rs
//! Что делает: решение 560 — итог доказательства и его слова:
//! (1) живой алерт 15.12.2026 (пара BabyDogeSwap, блок 139560217): расчёт 16308038351775894975 против квотера
//!   16348149623245774022 при допуске 0,11 % — расхождение 0,2454 %, пауза с цифрами (с неё начинается доказательство);
//! (2) итог по исходу шагов (check/quoter_fee_rule.rs verdict) перебором исходов: «прошла» — только когда комиссия
//!   доказана и записана (записано, уже такая, в книге не старше с тем же значением); иначе — первая пауза как есть
//!   или с припиской; не пауза на входе — как есть;
//! (3) ключ причины: приписки с разными числами — одна причина (pools/progress.rs reason_key);
//! (4) слова проверки «пара принимает прямой обмен» на записанных симуляциях ДРУГИХ пар
//!   (tests/data/v2_executor_balance_2026-11-15/sims.json, блок 133628447): итоги при принятой комиссии — принято;
//!   записанный откат шага 5 на 1 долю ниже («…: K») — «пара отклонила обмен (K)». Записи симуляций для пар
//!   BabyDogeSwap нет: принимает ли такая пара прямой обмен — не установлено.
//!
//! Кто вызывает: tests/v2_fee_router_560/mod.rs (mod rule).
//! От чего зависит: arb::venues::bsc_dex::{check::{quoter_compare, quoter_fee_pair, quoter_fee_rule, quoter_fee_sums,
//! v2_fee_proof}, quote::{quoter, v2_pair_sim}, pools::{progress, v2_router_fee, v2_router_fee_reg}}.
//! Настройки теста: dex.quoter_max_diff_pct = 0.11 — значение живого бота.

use std::str::FromStr;

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::Side;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::quoter_compare::{Cmp, judged};
use arb::venues::bsc_dex::check::quoter_fee_pair::{REJECTED, refusal, words};
use arb::venues::bsc_dex::check::quoter_fee_rule::{GONE, Step, UNFIT, UNPROVEN, newer, verdict};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::check::{quoter_fee_sums, v2_fee_proof};
use arb::venues::bsc_dex::pools::progress::reason_key;
use arb::venues::bsc_dex::pools::v2_router_fee::Found;
use arb::venues::bsc_dex::pools::v2_router_fee_reg::Set;
use arb::venues::bsc_dex::quote::quoter;
use arb::venues::bsc_dex::quote::v2_pair_sim::judge;

/// Блок живого алерта 15.12.2026.
const BLOCK: u64 = 139_560_217;

/// Первая пауза сверки на цифрах живого алерта (допуск 0,11 %). Ошибок нет.
async fn alert(tag: &str) -> Cmp {
    let c = crate::native_common::ctx(tag).await;
    let limit = Some(json!("0.11"));
    let scope = Scope::Venue("bsc_dex".into());
    c.settings
        .set("dex.quoter_max_diff_pct", scope, limit, "тест")
        .await
        .unwrap();
    let local = U256::from_str("16308038351775894975").unwrap();
    let remote = U256::from_str("16348149623245774022").unwrap();
    judged(
        quoter::judge(&c, local, remote, Decimal::ZERO).unwrap(),
        BLOCK,
    )
}

#[tokio::test]
async fn verdict_passes_only_a_proven_and_stored_fee() {
    let first = alert("v2fee560-verdict").await;
    let Cmp::Pause { why, nums, block } = first.clone() else {
        panic!("ждали паузу: {first:?}");
    };
    let n = nums.clone().unwrap();
    assert_eq!(block, BLOCK);
    assert_eq!(n.pct.round_dp(4), Decimal::from_str("0.2454").unwrap());
    assert_eq!(n.limit, Decimal::from_str("0.11").unwrap());
    // Пул не подошёл — первая пауза как есть, без приписки.
    assert_eq!(verdict(first.clone(), Step::NotAllowed), first);
    // Доказано и записано — «прошла» на блоке сверки.
    let stored = |pips, set| Step::Stored { pips, set };
    let in_book = |pips, block| Set::Newer(Found { pips, block });
    for set in [
        Set::Written { was: None },
        Set::Written { was: Some(3000) },
        Set::Same,
        in_book(0, BLOCK + 1),
    ] {
        assert_eq!(verdict(first.clone(), stored(0, set)), Cmp::Ok { block });
    }
    // Остальное — прежняя пауза с припиской: цифры и блок первой сверки на месте.
    let held = |step: Step, add: &str| {
        let want = Cmp::Pause {
            why: format!("{why}; {UNPROVEN}: {add}"),
            nums: nums.clone(),
            block,
        };
        assert_eq!(verdict(first.clone(), step), want);
    };
    held(Step::Unproven("мало сумм".into()), "мало сумм");
    held(stored(0, Set::Gone), GONE);
    held(stored(0, Set::Unfit), UNFIT);
    let later = "в книге комиссия с более нового блока: 500 из 1e6";
    held(stored(0, in_book(500, BLOCK + 1)), later);
    let same = "в книге другая комиссия с того же блока: 500 из 1e6";
    held(stored(0, in_book(500, BLOCK)), same);
    // Не пауза на входе — как есть: «прошла» из чужого итога не получается.
    let fail = Cmp::Fail("пул пуст".into());
    let written = stored(0, Set::Written { was: None });
    assert_eq!(verdict(fail.clone(), written), fail);
}

#[test]
fn notes_with_different_numbers_are_one_reason() {
    let found = |pips, block| Found { pips, block };
    let pairs = [
        (quoter_fee_sums::few(1, 1), quoter_fee_sums::few(0, 12)),
        (
            Some(v2_fee_proof::split((997_000, 997_000), (999_500, 999_500))),
            Some(v2_fee_proof::split((1, 20), (300, 4_000))),
        ),
        (
            Some(v2_fee_proof::many(2000, 2001)),
            Some(v2_fee_proof::many(7, 31_000)),
        ),
        (
            Some(v2_fee_proof::differs(0)),
            Some(v2_fee_proof::differs(2500)),
        ),
        (
            Some(refusal(0, REJECTED, Side::Buy)),
            Some(refusal(500, REJECTED, Side::Buy)),
        ),
        (
            Some(newer(found(0, 20), 10)),
            Some(newer(found(500, 139_565_901), 7)),
        ),
    ];
    for (a, b) in pairs {
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_ne!(a, b, "числа разные");
        assert_eq!(reason_key(&a), reason_key(&b), "{a} | {b}");
    }
    // Достаточно входов — причины «мало сумм» нет; текст называет обе настройки.
    assert_eq!(quoter_fee_sums::few(2, 2), None);
    let few = quoter_fee_sums::few(1, 2).unwrap();
    assert!(few.contains("check.probe_usdt") && few.contains("signal.probe_usd"));
}

#[test]
fn pair_words_on_recorded_simulations_of_other_pairs() {
    let path = "tests/data/v2_executor_balance_2026-11-15/sims.json";
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let ratio = |p: u32| (U256::from(1_000_000 - p), U256::from(1_000_000u32));
    let mut sides = 0;
    for (id, d) in rec["dex"].as_object().unwrap() {
        for s in ["buy", "sell"].iter().map(|k| &d[*k]) {
            if s.is_null() {
                continue;
            }
            let pips = d["fee_pips"].as_u64().unwrap() as u32;
            let amount: U256 = s["amount_in"].as_str().unwrap().parse().unwrap();
            let zero_in = s["token_in"] == d["token0"];
            let ok: Vec<CallResult> = serde_json::from_value(s["ok"].clone()).unwrap();
            let taken = judge(&ok, zero_in, amount, ratio(pips), Decimal::ZERO);
            assert_eq!(words(&taken), None, "{id}: пара приняла обмен");
            // Шаг 5 на 1 долю ниже — записанный откат; шаги 0–4 те же, шаг 6 при откате не разбирается.
            let mut bad = ok[..5].to_vec();
            bad.push(serde_json::from_value(s["below_1pip_last"].clone()).unwrap());
            bad.push(ok[6].clone());
            let low = judge(&bad, zero_in, amount, ratio(pips - 1), Decimal::ZERO);
            let (said, node) = words(&low).unwrap();
            assert_eq!(said, REJECTED, "{id}");
            assert!(node.ends_with(": K"), "{id}: {node}");
            sides += 1;
        }
    }
    assert_eq!(sides, 8, "6 покупок и 2 продажи записи");
}
