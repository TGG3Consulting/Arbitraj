//! Файл: tests/router_ledger_ethereum.rs
//! Что делает: решение 580 — тесты Т1, Т2, Т4, Т5 проекта (dexdex-notes/sashimi/design.md, п. 12) на записях SashimiSwap
//! Ethereum (блок 26 494 988): Т1 — покупки кошельков: выход бота = nominal у 73 оплаченных, отказ у 8 отказов кассы
//! (Н12: сравнение с nominal, не с credit, только ноги покупки); Т2 — пара UNI/WETH 0xe24b…: сторона WETH (касса 0)
//! мертва во всех потребителях, сторона UNI жива; Т4 — вид и флаги, ловушка Bakery; Т5 — пакетный путь, Sync,
//! CREATE2 всех 83 пар, снимок из ответов пачки; Н-П1 — признаки отката выплаты на ответах узла записи; Н1 — неизменная пара на новой голове не меняет поколение состояния.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/router_ledger_common, arb::venues::bsc_dex::{pools, quote}. Моков нет.

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, B256, Bytes, U256, aliases::U112};
use rust_decimal::Decimal;

use arb::core::types::PoolState;
use arb::venues::bsc_dex::pools::{abi_v2v3::IV2Pair, events, state_gen, exec_kind::{self, ExecKind}, families, family_variant::Variant, ledger_state, load_batch, verify};
use arb::venues::bsc_dex::quote::{bound_rate, depth_band, emptiness, pool_quote, spot};

mod router_ledger_common;
use router_ledger_common as rl;

/// Т1: только покупки; 73 оплаченных — выход = nominal записи, 8 отказов кассы (nominal > кассы Router02) — отказ.
#[tokio::test]
async fn t1_buys_paid_from_router_cash_only() {
    let ctx = rl::ctx("t1", "v2_router_ledger_v5").await;
    let (d, w) = (rl::registry(), rl::wallets());
    let (mut paid, mut refused) = (0, 0);
    for row in w["wallets"].as_array().unwrap() {
        let m = rl::pool(&d, row["pool"].as_str().unwrap());
        let e = rl::entry(&d, m, "v2_router_ledger_v5");
        let (input, amount, buy) = (rl::addr(&row["input"]), rl::units(&row["amount"]), &row["buy"]);
        let got = pool_quote::swap(&ctx, &e, input, true, amount);
        if buy["stage"] == "paid" {
            assert_eq!(got.unwrap().amount_out, rl::units(&buy["nominal"]), "{}", row["pool"]);
            paid += 1;
        } else if buy["stage"] == "settlement" && !rl::units(&buy["nominal"]).is_zero() {
            let out = m["tokens"].as_array().unwrap().iter().find(|t| **t != row["input"]).unwrap();
            assert!(rl::units(&buy["nominal"]) > rl::cash(&d, out));
            assert!(got.is_err(), "{}", row["pool"]);
            refused += 1;
        }
    }
    assert_eq!((paid, refused), (73, 8));
}

/// Т2: UNI/WETH 0xe24b…: учёт 32 345 WETH, касса Router02 по WETH = 0 — сторона WETH мертва, сторона UNI жива.
#[tokio::test]
async fn t2_dead_weth_side_live_uni_side() {
    let ctx = rl::ctx("t2", "v2_router_ledger_v5").await;
    let d = rl::registry();
    let e = rl::entry(&d, rl::pool(&d, rl::UNI_WETH), "v2_router_ledger_v5");
    let (uni, weth) = (e.pool.token0, e.pool.token1);
    for amount in [1u64, 1_000, 10u64.pow(15), 9 * 10u64.pow(18)] {
        assert!(pool_quote::swap(&ctx, &e, uni, true, U256::from(amount)).is_err());
    }
    assert!(pool_quote::swap(&ctx, &e, weth, true, U256::from(10u64.pow(18))).is_ok());
    assert!(spot::coins_for(&e, U256::from(10u64.pow(18))).is_none());
    let (_, sell, _) = depth_band::band_units(&e, Decimal::from(2), &Err("не нужен".into())).unwrap();
    assert!(sell.is_zero());
    assert!(bound_rate::rate(&ctx, &e, uni).unwrap().num.is_zero());
    assert!(!bound_rate::rate(&ctx, &e, weth).unwrap().num.is_zero());
    assert!(!emptiness::empty(&e));
}

/// Т4: вид наблюдения и вид шага SashimiSwap, флаги (graphable, tradable, fork) = (да, нет, да) как у Oasis; Bakery —
/// прежний V2RouterCreate2 без шага.
#[tokio::test]
async fn t4_kinds_flags_and_bakery_trap() {
    for (kind, step) in [("v2_router_ledger", None), ("v2_router_ledger_v5", Some(ExecKind::Basin))] {
        let f = families::make("sashimiswap", kind).unwrap();
        assert_eq!((f.variant, f.executor_kind), (Variant::RouterLedger, step));
        assert_eq!((f.graphable, f.tradable, f.fork), (true, false, true));
        assert_eq!(exec_kind::of(kind), step);
        let ctx = rl::ctx(&format!("t4-{kind}"), kind).await;
        let req = families::required(&ctx, f);
        for k in ["dex.factory", "dex.pool_code_hashes", "dex.router", "dex.router_runtime_hash", "dex.v2_fee_pct"] {
            assert!(req.contains(&k), "{kind}: {k}");
        }
        assert_eq!(req.contains(&"dex.module_runtime_hashes"), step.is_some());
    }
    let bakery = families::make("bakeryswap-base", "v2_fork_router_create2").unwrap();
    assert_eq!((bakery.variant, bakery.executor_kind), (Variant::V2RouterCreate2, None));
    assert!(!bakery.variant.screen_direct() && Variant::RouterLedger.screen_direct());
}

/// Т5: пакетный путь (one_by_one), Sync → недостоверна, CREATE2 всех пар записи, снимок из ответов пачки.
#[tokio::test]
async fn t5_batch_path_sync_create2_and_answers() {
    let ctx = rl::ctx("t5", "v2_router_ledger_v5").await;
    let d = rl::registry();
    let f = families::make("sashimiswap", "v2_router_ledger_v5").unwrap();
    assert!(load_batch::one_by_one(f) && f.variant.v2_block_state());
    let init: B256 = d["origin"]["creation_code_hash"].as_str().unwrap().parse().unwrap();
    for m in d["pools"].as_array().unwrap() {
        let t = m["tokens"].as_array().unwrap();
        assert_eq!(verify::v2_create2(rl::addr(&d["factory"]), rl::addr(&t[0]), rl::addr(&t[1]), init), rl::addr(&m["pool"]));
    }
    let m = rl::pool(&d, rl::UNI_WETH);
    let mut e = rl::entry(&d, m, "v2_router_ledger_v5");
    let ev = IV2Pair::Sync { reserve0: U112::from(1u8), reserve1: U112::from(1u8) }.encode_log_data();
    let log: Log = serde_json::from_value(serde_json::json!({"address": m["pool"], "topics": ev.topics(), "data": ev.data,
        "blockNumber": "0x1", "blockHash": format!("{:#066x}", 1), "transactionHash": format!("{:#066x}", 2),
        "transactionIndex": "0x0", "logIndex": "0x0", "removed": false})).unwrap();
    assert!(matches!(events::apply(&mut e, &log), events::Applied::Refresh(_)));
    assert!(!e.valid);
    let word = |v: U256| Bytes::from(v.to_be_bytes::<32>().to_vec());
    let r = m["router_ledger"].as_array().unwrap();
    let mut reserves = word(rl::units(&m["reserves"][0])).to_vec();
    reserves.extend(word(rl::units(&m["reserves"][1])).iter());
    reserves.extend([0u8; 32]);
    let reserves = Bytes::from(reserves);
    let t = m["tokens"].as_array().unwrap();
    let (c0, c1) = (word(rl::cash(&d, &t[0])), word(rl::cash(&d, &t[1])));
    let (l0, l1) = (word(rl::units(&r[0])), word(rl::units(&r[1])));
    let holder: Address = rl::addr(&d["origin"]["router"]);
    let s = ledger_state::from_answers(&ctx, f, [&reserves, &l0, &l1, &c0, &c1], holder).unwrap();
    assert_eq!(s.cash, [rl::cash(&d, &t[0]), rl::cash(&d, &t[1])]);
    assert_eq!((s.cap, s.holder), (s.cash, holder));
    assert!(matches!(rl::entry(&d, m, "v2_router_ledger_v5").pool.state, PoolState::Ledger(_)));
    let wrong = word(rl::units(&r[0]) + U256::ONE);
    assert!(ledger_state::from_answers(&ctx, f, [&reserves, &wrong, &l1, &c0, &c1], holder).is_err());
}

/// Н1 (критика реализации 580): та же пара, перечитанная на следующей голове с теми же ответами, — то же поколение
/// состояния (dex.per_block_skip_same её не шлёт ядру); другая касса держателя — новое поколение.
#[test]
fn n1_same_answers_next_head_same_generation() {
    let d = rl::registry();
    let a = rl::entry(&d, rl::pool(&d, rl::UNI_WETH), "v2_router_ledger_v5");
    let mut b = a.clone();
    b.pool.block += 1;
    b.synced_block += 1;
    assert!(state_gen::same(&a, &b));
    let PoolState::Ledger(s) = &mut b.pool.state else { unreachable!() };
    s.cash[0] -= U256::ONE;
    s.cap[0] = s.cash[0];
    assert!(!state_gen::same(&a, &b));
}

/// Н-П1 (повтор критики 580): признак «откат выплаты держателя» журнала dex.router_ledger (exec/ledger_exec.rs) — на ответах
/// узла записи кошельков: да — ровно у 8 отказов кассы (выход > кассы Router02: Redeem failed, redeemTokens zero,
/// TransferHelper: TRANSFER_FAILED); нет — у INSUFFICIENT_OUTPUT_AMOUNT и откатов разрешения/котировки продажи.
#[test]
fn np1_payout_markers_on_recorded_node_errors() {
    let (d, w) = (rl::registry(), rl::wallets());
    let (mut yes, mut no) = (0, 0);
    for row in w["wallets"].as_array().unwrap() {
        let m = rl::pool(&d, row["pool"].as_str().unwrap());
        for (leg, input) in [("buy", true), ("sell", false)] {
            let x = &row[leg];
            let msg = match x["stage"].as_str() {
                Some("settlement") => x["error"]["message"].as_str().unwrap(),
                Some("allowance_or_quote") => x["result"][0]["error"]["message"].as_str().unwrap(),
                _ => continue,
            };
            let t = m["tokens"].as_array().unwrap();
            let out = t.iter().find(|v| (**v == row["input"]) != input).unwrap();
            let refused = x["stage"] == "settlement" && rl::units(&x["nominal"]) > rl::cash(&d, out);
            assert_eq!(arb::venues::bsc_dex::exec::ledger_exec::ledger_payout(msg), refused, "{msg}");
            if refused { yes += 1 } else { no += 1 }
        }
    }
    assert_eq!((yes, no), (8, 38));
}
