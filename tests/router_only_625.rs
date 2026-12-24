//! Файл: tests/router_only_625.rs
//! Что делает: решение 625 (К31) — пара, принимающая обмен только от своего роутера, на записи tests/data/router_only_625 (BSC, два
//! узла, один блок; три пары BabyDogeSwap и пара PancakeSwap V2 для сравнения, обе стороны):
//! 1. вызовы записи — вызовы бота (quote/v2_pair_calls.rs, check/quoter_fee_router.rs build), побайтно;
//! 2. прямой обмен BabyDogeSwap — «обмен откатился иначе», и с заведомо большой комиссией тоже (это не заниженная комиссия); через dex.router на том же блоке — проходит, и пара отдаёт не меньше
//!    формулы с комиссией роутера: свидетель условия (г). Комиссия записи на 0,3 % ниже настоящей — «отдала меньше», а обмен через роутер прошёл;
//! 3. PancakeSwap V2 принимает прямой обмен, с большой комиссией тоже;
//! 4. признак: шаг исполнителя закрыт у котировки и у готового маршрута, причина — на экране; другая пара той же DEX не затронута;
//!    закрыты обе стороны — признак снимается, только когда открылись обе; новый роутер или код — признак новый.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex. Моков нет: ответы — запись.

mod route_common;

use alloy_primitives::{Address, B256, U256, keccak256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{PoolRef, Side};
use arb::venues::bsc_dex::check::quoter_fee_pair::{FAILED, UNDERPAID, words};
use arb::venues::bsc_dex::check::quoter_fee_router::WIDE;
use arb::venues::bsc_dex::check::router_swap::{build, judged};
use arb::venues::bsc_dex::check::simulate::{Call, CallResult};
use arb::venues::bsc_dex::check::state::PoolFacts;
use arb::venues::bsc_dex::exec::executor::entry;
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::pools::router_only::{self, Mark, WHY};
use arb::venues::bsc_dex::pools::{pool_note, v2_router_fee};
use arb::venues::bsc_dex::quote::cycle_grade;
use arb::venues::bsc_dex::quote::v2_pair_sim::{Sim, judge};
use arb::venues::bsc_dex::quote::{v2_pair_calls, v2_pair_quote};

const BABY: &str = "0xc9a0f685f39d05d835c369036251ee3aeaaf3c47";

fn record() -> Value {
    serde_json::from_str(include_str!("data/router_only_625/record.json")).unwrap()
}

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

/// Сторона записи: пара, (вход, выход), сумма, комиссия, вход — token0 ли.
fn side(c: &Value) -> (Address, (Address, Address), U256, u32, bool) {
    let zero_in = c["zero_in"].as_bool().unwrap();
    let (a, b) = (addr(&c["token0"]), addr(&c["token1"]));
    let amount = U256::from_str_radix(c["amount"].as_str().unwrap(), 10).unwrap();
    let fee = c["fee_pips"].as_u64().unwrap() as u32;
    (addr(&c["pair"]), if zero_in { (a, b) } else { (b, a) }, amount, fee, zero_in)
}

fn ratio(pips: u32) -> (U256, U256) {
    (U256::from(1_000_000 - pips), U256::from(1_000_000))
}

fn shown(list: &[Call]) -> Value {
    list.iter().map(|x| json!({ "from": x.from, "to": x.to, "input": x.input })).collect()
}

/// Ответы двух узлов на вызовы `what`.
fn answers(c: &Value, what: &str) -> Vec<Vec<CallResult>> {
    let nodes = c[what]["answers"].as_array().unwrap();
    assert_eq!(nodes.len(), 2);
    nodes.iter().map(|n| serde_json::from_value(n.clone()).unwrap()).collect()
}

#[test]
fn recorded_requests_are_the_bots_requests() {
    let who = (v2_pair_quote::executor(), v2_pair_quote::owner());
    for c in record()["cases"].as_array().unwrap() {
        let (pair, tokens, amount, fee, _) = side(c);
        let direct = v2_pair_calls::build(pair, tokens, fee, amount, who).unwrap();
        assert_eq!(shown(&direct), c["direct"]["calls"]);
        let wide = v2_pair_calls::build(pair, tokens, WIDE, amount, who).unwrap();
        assert_eq!(shown(&wide), c["wide"]["calls"]);
        let own = build(pair, tokens, amount, (addr(&c["router"]), who.1)).unwrap();
        assert_eq!(shown(&own), c["router_swap"]["calls"]);
    }
}

#[test]
fn only_the_router_is_let_in() {
    let limit = Decimal::new(11, 2);
    let (mut closed, mut open) = (0, 0);
    for c in record()["cases"].as_array().unwrap() {
        let (pair, _, amount, fee, zero_in) = side(c);
        for wide in answers(c, "wide") {
            let got = judge(&wide, zero_in, amount, ratio(WIDE), limit);
            let shut = matches!(&got, Sim::Failed(w) if w.contains("Not Allowed"));
            assert_eq!(shut, c["router"] == BABY, "{pair}: {got:?}");
            assert!(shut || !matches!(got, Sim::Failed(_) | Sim::Rejected(_) | Sim::Prep(_)), "{pair}: {got:?}");
        }
        for (direct, own) in answers(c, "direct").iter().zip(answers(c, "router_swap")) {
            let direct = judge(direct, zero_in, amount, ratio(fee), limit);
            let (sim, passed) = judged(own.clone(), zero_in, amount, ratio(fee), limit);
            assert!(passed && matches!(sim, Sim::Ok { .. }), "{pair}: через роутер — {sim:?}");
            if c["router"] != BABY {
                assert!(matches!(direct, Sim::Ok { .. }), "{pair}: {direct:?}");
                open += 1;
                continue;
            }
            let (said, node) = words(&direct).unwrap();
            assert!(said == FAILED && node.contains("Not Allowed"), "{pair}: {said}: {node}");
            closed += 1;
            // Комиссия на 0,3 % ниже настоящей: пара отдала меньше расчёта, но роутер пустила — признак верен.
            if fee >= 3000 {
                let (sim, passed) = judged(own, zero_in, amount, ratio(fee - 3000), limit);
                assert!(passed && words(&sim).unwrap().0 == UNDERPAID, "{sim:?}");
            }
        }
    }
    assert_eq!((closed, open), (12, 4), "три пары и одна для сравнения, две стороны, два узла");
}

#[tokio::test]
async fn the_mark_closes_only_the_executor_step() {
    let c = record()["cases"][0].clone();
    let (pair, (token_in, token_out), ..) = side(&c);
    let ctx = route_common::ctx().await;
    let e = route_common::base("v2_fork", Some(3000), pair, token_out, token_in);
    let other = route_common::base("v2_fork", Some(3000), Address::repeat_byte(0x62), token_out, token_in);
    assert!(v2_router_fee::plain(&e));
    let (reg, r) = (Registry::default(), &e.pool.reference);
    let open = |e: &Entry| {
        let r = &e.pool.reference;
        let all = [entry::fits(&ctx, e).is_ok(), entry::fits_ok(&ctx, e), entry::route_fits(&ctx, &reg, e.family, r)];
        assert!(all.iter().all(|x| *x == all[0]), "котировка и готовый маршрут решают одинаково: {all:?}");
        all[0]
    };
    assert!(open(&e), "признака нет — как раньше");
    let code: Value = {
        let raw = include_bytes!("data/router_only_625/router_code.json.gz");
        serde_json::from_reader(flate2::read::GzDecoder::new(&raw[..])).unwrap()
    };
    let code = keccak256(alloy_primitives::hex::decode(code[BABY].as_str().unwrap()).unwrap());
    let mark = Mark { router: BABY.parse().unwrap(), code, token_in, block: 1 };
    assert!(router_only::set(&ctx, r, mark), "новый признак — строка журнала");
    assert!(!router_only::set(&ctx, r, Mark { block: 2, ..mark }), "тот же роутер и код — без строки");
    assert!(router_only::set(&ctx, r, Mark { code: B256::ZERO, ..mark }), "код роутера сменился");
    assert!(!open(&e) && open(&other), "другие пары DEX не затронуты");
    assert!(entry::fits(&ctx, &e).unwrap_err().contains(WHY));
    // Круг через такую пару не занимает место отбора.
    for side in [Side::Buy, Side::Sell] {
        let tier = |e: &Entry| cycle_grade::grade(&ctx, e, &PoolFacts::default(), side);
        assert_eq!(tier(&e), Err(WHY.to_string()));
        assert_ne!(tier(&other), Err(WHY.to_string()));
    }
    assert_eq!(pool_note::list(&ctx, r), [WHY.to_string()]);
    // Закрыта и продажа (так пишет условие «г»): открылась одна сторона — признак стоит, обе — снят.
    router_only::set(&ctx, r, Mark { token_in: token_out, ..mark });
    let sides = |r: &PoolRef| router_only::sides(ctx.place.id, r).len();
    assert_eq!(sides(r), 2);
    assert!(!router_only::clear(&ctx, r, token_in) && !open(&e) && sides(r) == 1);
    assert_eq!(pool_note::list(&ctx, r), [WHY.to_string()]);
    assert!(router_only::clear(&ctx, r, token_out) && open(&e) && sides(r) == 0);
    assert!(pool_note::list(&ctx, r).is_empty());
    assert!(!router_only::clear(&ctx, r, token_out), "снимать нечего");
}
