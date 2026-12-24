//! Файл: tests/v4native_617_hooks.rs
//! Что проверяет: решение 617 — пулы V4 / Infinity с крючком (нативные и ERC-20) открывает только своя проба через исполнитель,
//! на записях 35 пулов четырёх сетей (tests/v4native_hooks):
//! 1. разбор пробы (check/pass_judge.rs): 32 пула проходят (28 доказанных правилом записи и 4, где получено = квотер, а событие
//!    Swap показывает другое или его нет — выход считается по приходу); цена зависит от вызывающего (0x06aaefa9) и продать
//!    нельзя (0x29bb76ca, 0x36b249bd) — отвергнуты;
//! 2. допуск (exec/executor/entry.rs fits = fits_ok): без факта закрыты все 35; факт без отпечатка крючка и просроченный не
//!    действуют; с фактом своей пробы — ровно 32; без dex.v4_native_exec нативные закрыты и с ним;
//! 3. проба зовёт исполнитель ровно тем вызовом, что исполнен в записи (check/pass_calls.rs call_of);
//! 4. крючок-прокси не берётся продажей пути «биржа → DEX», но берётся кругом (quote/hook_code_gate.rs).
//!
//! От чего зависит: route_common, v4native_node (локальный узел), v4native_rec, v4native_hooks, flate2.

mod route_common;
mod v4native_hooks;
mod v4native_node;
mod v4native_rec;

use std::io::Read;
use std::time::Duration;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256, hex};
use serde_json::{Value, json};

use arb::core::types::{HookGroup, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::pass_judge::Outcome;
use arb::venues::bsc_dex::check::{hook_code, pass_calls};
use arb::venues::bsc_dex::ctx::BSC_ID;
use arb::venues::bsc_dex::exec::executor::abi::ArbExecutor;
use arb::venues::bsc_dex::exec::executor::entry;
use arb::venues::bsc_dex::exec::executor::pool_pass::{self, Fact, State};
use arb::venues::bsc_dex::pools::hooks;
use arb::venues::bsc_dex::pools::v4_native::is_native;
use arb::venues::bsc_dex::pools::v4_native_gate::{Gate, SWITCH};
use arb::venues::bsc_dex::quote::hook_code_gate;
use v4native_hooks::{CLOSED, DEX, HOUR, NETS, Pool, bound, dir, id, idents, open, pool_entry, pools, setup};
use v4native_node::set;
use v4native_rec::{adr, txt};

#[test]
fn probe_opens_by_arrival_and_rejects_the_rest() {
    let all: Vec<Pool> = NETS.iter().flat_map(|n| pools(n)).collect();
    let passed: Vec<&Pool> = all.iter().filter(|p| p.outcome == Outcome::Passed).collect();
    assert_eq!((all.len(), passed.len()), (35, 32));
    // 28 — получено = квотер = кредит Swap; ещё 4 — доля крючка после обмена или обмен без события: по приходу проходят.
    let proven = passed.iter().filter(|p| p.credit.iter().all(|c| *c == Some(true))).count();
    let mut share: Vec<&str> = passed.iter().filter(|p| p.credit.iter().any(|c| *c != Some(true))).map(|p| id(p)).collect();
    share.sort();
    assert_eq!((proven, share), (28, vec!["0x05da2eb0", "0x6ba69425", "0x6f42a3aa", "0xd770333b"]));
    for p in all.iter().filter(|p| p.outcome != Outcome::Passed) {
        assert!(CLOSED.contains(&id(p)), "{}: {:?}", id(p), p.outcome);
        let Outcome::Rejected(why) = &p.outcome else { panic!("{}: {:?}", id(p), p.outcome) };
        let want = if id(p) == "0x06aaefa9" { "покупка: получено" } else { "продажа: крючок" };
        assert!(why.starts_with(want), "{}: {why}", id(p));
    }
}

#[tokio::test]
async fn every_pool_opens_only_by_its_own_probe() {
    let x = Address::repeat_byte(0x61);
    let (p, _n) = setup(x).await;
    let (mut natives, mut opened) = (0, 0);
    for net in NETS {
        let known = idents(net);
        for pool in pools(net) {
            let e = pool_entry(&p, &pool.row);
            let hook = adr(&pool.row["hooks"]);
            let ident = *known.iter().find(|i| i.hook == hook).expect("крючок в hook_idents");
            hook_code::note(BSC_ID, ident);
            if txt(&pool.row["fam"]) != "v4" {
                set(&p, "dex.vault", Scope::Dex(DEX.into()), pool.row["step_pool"].clone()).await;
            }
            assert!(!open(&p, &e), "{net} {}: без пробы открыт", id(&pool));
            let state = match pool.outcome.clone() {
                Outcome::Passed => State::Passed,
                Outcome::Rejected(why) => State::Rejected { why, deal: false },
                Outcome::Unchecked(why) => State::Unchecked(why),
            };
            let put = |hook| pool_pass::put(BSC_ID, x, &e.pool.reference, Fact { state: state.clone(), at: chrono::Utc::now(), block: None, hook });
            put(None);
            assert!(!open(&p, &e), "{net} {}: факт без отпечатка крючка не действует", id(&pool));
            put(bound(ident, HOUR * 3));
            assert!(!open(&p, &e), "{net} {}: срок вышел", id(&pool));
            put(bound(ident, Duration::ZERO));
            assert_eq!(open(&p, &e), !CLOSED.contains(&id(&pool)), "{net} {}: {:?}", id(&pool), entry::fits(&p.ctx, &e));
            natives += usize::from(is_native(&e));
            opened += usize::from(open(&p, &e));
            if is_native(&e) {
                set(&p, SWITCH, Scope::Dex(DEX.into()), json!(false)).await;
                assert!(!open(&p, &e), "без dex.v4_native_exec нативный пул закрыт");
                set(&p, SWITCH, Scope::Dex(DEX.into()), json!(true)).await;
            }
        }
    }
    assert_eq!((opened, natives), (32, 17));
}

#[tokio::test]
async fn probe_calls_exactly_what_the_record_executed() {
    let (p, _n) = setup(Address::repeat_byte(0x62)).await;
    for net in NETS {
        let raw = std::fs::File::open(format!("{}/raw_rpc.json.gz", dir(net))).unwrap();
        let mut text = String::new();
        flate2::read::GzDecoder::new(raw).read_to_string(&mut text).unwrap();
        let raw: Vec<Value> = serde_json::from_str(&text).unwrap();
        let sims = raw.iter().filter(|r| r["method"] == "eth_simulateV1");
        let calls = sims.flat_map(|r| r["params"][0]["blockStateCalls"][0]["calls"].as_array().unwrap());
        let done: Vec<ArbExecutor::executeCall> = calls
            .filter_map(|c| c["input"].as_str().or(c["data"].as_str()))
            .filter_map(|d| ArbExecutor::executeCall::abi_decode(&hex::decode(d).unwrap()).ok())
            .collect();
        for pool in pools(net) {
            let e = pool_entry(&p, &pool.row);
            if txt(&pool.row["fam"]) != "v4" {
                set(&p, "dex.vault", Scope::Dex(DEX.into()), pool.row["step_pool"].clone()).await;
            }
            let (tin, tout) = (adr(&pool.row["token_in"]), adr(&pool.row["token_out"]));
            let amount = U256::from_str_radix(txt(&pool.row["amount_in"]), 10).unwrap();
            let k = e.family.executor_kind.unwrap();
            let c = pass_calls::call_of(&p.ctx, &e, k, (tin, tout, amount), Address::repeat_byte(0x62), 1).unwrap();
            let same = |d: &&ArbExecutor::executeCall| {
                (d.tokenIn, d.amountIn, d.tokenOut) == (tin, amount, tout) && d.steps == c.steps
            };
            assert!(done.iter().any(|d| same(&d)), "{net} {}: такого вызова в записи нет", id(&pool));
        }
    }
}

#[tokio::test]
async fn proxy_hook_is_not_a_sale_of_the_path() {
    let (p, _n) = setup(Address::repeat_byte(0x64)).await;
    let mut proxies = 0;
    for net in NETS {
        for pool in pools(net) {
            let e = pool_entry(&p, &pool.row);
            let hook = adr(&pool.row["hooks"]);
            let mut q = p.quoting();
            let check = |q: &_, side, gate| hook_code_gate::check(q, &e, side, gate);
            let ident = *idents(net).iter().find(|i| i.hook == hook).unwrap();
            hook_code::note(BSC_ID, ident);
            let acts = hooks::effective_group(&e) != Some(HookGroup::A);
            assert!(check(&q, Side::Sell, Gate::Exec).is_ok(), "не продажа пути");
            q.checks = q.checks.for_path_sale(true);
            assert_eq!(check(&q, Side::Sell, Gate::Exec).is_err(), ident.proxy() && acts, "{net} {hook:#x}");
            assert!(check(&q, Side::Sell, Gate::Cycle).is_ok(), "круг берёт");
            proxies += usize::from(ident.proxy() && acts);
        }
    }
    assert!(proxies > 0);
}
