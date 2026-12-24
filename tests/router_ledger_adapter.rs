//! Файл: tests/router_ledger_adapter.rs
//! Что проверяет: решение 580 — Т8 (запись 580-R3): адаптер RouterLedgerAdapter на настоящих балансах. На блоке 26 494 988 у
//! архивного узла — по одной eth_simulateV1 без подмен на каждую покупку записи кошельков SashimiSwap
//! (tests/data/router_ledger_ethereum_<дата>/adapter.json.gz, tools/public_record/router_ledger.py): CREATE адаптера кодом
//! карточки → approve → swapFrom. Сверяется:
//! 1. код, который создал CREATE, — принятый хеш dex.module_runtime_hashes профиля sashimiswap;
//! 2. выплата в пределах кассы — расчёт бота (pool_quote::swap) проходит, шаг проходит, ответ swapFrom = выплате;
//! 3. выплата больше кассы — бот отказывает, шаг откатывается;
//! 4. получатель = пара — откат; покупка и продажа обратно через адаптер (касса с зачётом входа) — проходят, у бота — цикл.
//!
//! Т7 (запись 580-R2, cash.json.gz): в блоке 26 659 409 обмен одной пары меняет кассу Router02 — у остальных 16 пар с
//! её монетами нет Sync и учёт прежний, а касса другая. По ответам пачки обоих блоков (ledger_state::from_answers — разбор
//! per_block_ledger.rs): потолок хопа = новой кассе, поколение состояния новое (ядро получит пару), код держателя —
//! dex.router_runtime_hash. Глубина в этом блоке не меняется: касса SASHIMI больше учёта каждой пары; блока, где касса стала
//! меньше учёта чужой пары, в просмотренных блоках нет.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/router_ledger_common, arb::venues::bsc_dex::{pools, quote}. Моков нет.

use std::path::PathBuf;
use std::str::FromStr;

use alloy_primitives::{Address, Bytes, U256, hex, keccak256};
use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::types::PoolState;
use arb::venues::bsc_dex::pools::{ledger_state, state_gen};
use arb::venues::bsc_dex::quote::{cycle, pool_quote};

mod router_ledger_common;
use router_ledger_common as rl;

/// Файл последней записи tests/data/router_ledger_ethereum_*. Паника — записи нет.
fn record(name: &str) -> Value {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .expect("tests/data")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("router_ledger_ethereum_")))
        .collect();
    dirs.sort();
    let dir = dirs.pop().expect("нет записи: tools/public_record/router_ledger.py");
    rl::archive(&std::fs::read(dir.join(name)).expect(name))
}

fn passed(call: &Value) -> bool {
    call["status"] == "0x1"
}

/// Ответ swapFrom — полученная сумма.
fn received(call: &Value) -> U256 {
    U256::from_be_slice(&hex::decode(call["returnData"].as_str().unwrap()).unwrap())
}

#[test]
fn created_code_is_the_accepted_module() {
    let rec = record("adapter.json.gz");
    let rows: Vec<Value> = serde_json::from_str(include_str!("../config/first_run_dex.json")).unwrap();
    let profile = &rows.iter().find(|r| r["id"] == "sashimiswap" && r["chain_id"] == 1).unwrap()["settings"];
    let first = &rec["rows"][0]["calls"][0];
    assert!(passed(first), "CREATE откатился: {first}");
    let hash = format!("{:#x}", keccak256(hex::decode(first["returnData"].as_str().unwrap()).unwrap()));
    let accepted = profile["dex.module_runtime_hashes"].as_array().unwrap();
    assert!(accepted.iter().any(|h| *h == hash.as_str()), "код адаптера {hash} не принят профилем");
    for r in &rec["rows"].as_array().unwrap()[1..] {
        assert_eq!(r["calls"][0]["returnData"], format!("keccak:{}", &hash[2..]).as_str(), "{}", r["pool"]);
    }
}

#[tokio::test]
async fn t8_adapter_pays_exactly_when_the_bot_quotes() {
    let ctx = rl::ctx("t8", "v2_router_ledger_v5").await;
    let (d, w, rec) = (rl::registry(), rl::wallets(), record("adapter.json.gz"));
    let wallets = w["wallets"].as_array().unwrap();
    let (mut paid, mut refused, mut cycles, mut to_pair) = (0, 0, 0, 0);
    for r in rec["rows"].as_array().unwrap() {
        let calls = r["calls"].as_array().unwrap();
        let what = format!("{} {} {}", r["pool"], r["input"], r["amount"]);
        assert!(passed(&calls[1]), "{what}: approve");
        if r["recipient"] == r["pool"] {
            assert!(!passed(&calls[2]), "{what}: получатель = пара прошёл");
            to_pair += 1;
            continue;
        }
        let same = |x: &&Value| ["pool", "input", "amount", "payer"].iter().all(|k| x[*k] == r[*k]);
        let row = wallets.iter().find(same).unwrap_or_else(|| panic!("{what}: нет в записи кошельков"));
        let e = rl::entry(&d, rl::pool(&d, r["pool"].as_str().unwrap()), "v2_router_ledger_v5");
        let (input, amount) = (rl::addr(&r["input"]), rl::units(&r["amount"]));
        let ours = pool_quote::swap(&ctx, &e, input, true, amount);
        assert_eq!(ours.is_ok(), passed(&calls[2]), "{what}: бот {ours:?}, адаптер {}", calls[2]);
        let Ok(ours) = ours else {
            refused += 1;
            continue;
        };
        // nominal — перевод роутера (его считает бот), credit — приход кошельку (у монет с налогом меньше).
        assert_eq!(ours.amount_out, rl::units(&row["buy"]["nominal"]), "{what}");
        assert_eq!(received(&calls[2]), rl::units(&row["buy"]["credit"]), "{what}: ответ swapFrom");
        paid += 1;
        if let Some(back) = calls.get(4) {
            assert!(passed(back), "{what}: обратный обмен {back}");
            let other = rl::addr(&r["output"]);
            let legs = [rl::leg(&e, input, other), rl::leg(&e, other, input)];
            let start = Decimal::from_str(&amount.to_string()).unwrap();
            assert!(cycle::eval(&ctx, &legs, start).is_ok(), "{what}: цикл бота отказан");
            cycles += 1;
        }
    }
    assert_eq!((paid, refused, cycles, to_pair), (73, 8, 56, 1));
}

#[tokio::test]
async fn t7_cash_moves_without_the_pair_event() {
    let ctx = rl::ctx("t7", "v2_router_ledger_v5").await;
    let (d, rec) = (rl::registry(), record("cash.json.gz"));
    let holder: Address = rl::addr(&rec["holder"]);
    let bytes = |v: &Value| -> Bytes { hex::decode(v.as_str().unwrap()).unwrap().into() };
    let blocks = rec["blocks"].as_array().unwrap();
    assert_eq!(rl::units(&d["origin"]["router"]), rl::units(&rec["holder"]));
    for b in blocks {
        let hash = format!("{:#x}", keccak256(bytes(&b["holder_code"])));
        assert_eq!(d["origin"]["router_runtime"], hash.as_str(), "код держателя");
    }
    let traded: Vec<&str> = rec["sync"].as_array().unwrap().iter().map(|l| l["address"].as_str().unwrap()).collect();
    assert!(!traded.is_empty(), "в блоке нет Sync ни одной пары");
    let (mut moved, mut same) = (0, 0);
    for (pool, p) in blocks[0]["pairs"].as_object().unwrap() {
        if traded.contains(&pool.as_str()) {
            continue;
        }
        let read = |b: &Value| {
            let (p, t) = (&b["pairs"][pool], &p["tokens"]);
            let answers = [&p["reserves"], &p["ledger"][0], &p["ledger"][1]].map(&bytes);
            let cash = [0, 1].map(|i| bytes(&b["cash"][t[i].as_str().unwrap()]));
            let mut e = rl::entry(&d, rl::pool(&d, pool), "v2_router_ledger_v5");
            let s = ledger_state::from_answers(&ctx, e.family, [&answers[0], &answers[1], &answers[2], &cash[0], &cash[1]], holder)
                .unwrap_or_else(|x| panic!("{pool}: {x:?}"));
            e.pool.state = PoolState::Ledger(Box::new(s.clone()));
            (e, s)
        };
        let ((e0, s0), (e1, s1)) = (read(&blocks[0]), read(&blocks[1]));
        assert_eq!(s0.reserves, s1.reserves, "{pool}: учёт изменился без Sync");
        assert_eq!(s1.cap, s1.cash, "{pool}: потолок хопа не равен новой кассе");
        assert_eq!(state_gen::same(&e0, &e1), s0.cash == s1.cash, "{pool}: поколение состояния");
        if s0.cash == s1.cash { same += 1 } else { moved += 1 }
    }
    assert!(moved > 0, "пар с другой кассой нет (без изменений {same})");
}
