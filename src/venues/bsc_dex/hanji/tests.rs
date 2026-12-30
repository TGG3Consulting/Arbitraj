//! Сверки на реальном объёме cbBTC/USDC из архива Hanji.
use super::{quantity::limit_price, routing::eligible_baseline};
use crate::core::types::{
    Asset, ChainId, Cost, CostKind, DexRoute, Quote, RouteMode, Side, VenueId,
};
use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::Value;
#[tokio::test]
async fn an_outer_hanji_order_keeps_its_first_prepared_identity_across_restart() {
    use super::{execute::Marker, wire::Proof};
    use crate::{
        core::types::TradeRequest,
        gateway::{pending::PendingRef, settlement_intent as intent},
        storage::db::Db,
    };
    use alloy_primitives::{U64, keccak256};
    let v: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/first_run_dex_2026-11-26/hanji_executor_receipts.json"
    ))
    .unwrap();
    let market: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/first_run_dex_2026-11-26/hanji_base.json"
    ))
    .unwrap();
    let source = &v["evidence"][0];
    let order: Proof = serde_json::from_value(source["order"].clone()).unwrap();
    let original = &market["markets"][0]["fills"][0];
    let key = format!(
        "{}:{:#x}:{}:buy",
        v["block_hash"].as_str().unwrap(),
        order.market,
        original["budget_y"]
    );
    assert_eq!(order.leg, keccak256(key.as_bytes()));
    let req = TradeRequest {
        venue: VenueId("base_dex".into()),
        asset: Asset {
            ticker: "cbBTC".into(),
            contract: Some(order.output),
            chain: Some(ChainId("base".into())),
        },
        side: Side::Buy,
        qty: Decimal::new(original["received_x"].as_i64().unwrap(), 8),
        worst_price: crate::core::types::OwnPx::for_test(Decimal::new(original["debited_y"].as_i64().unwrap(), 6)
            / Decimal::new(original["received_x"].as_i64().unwrap(), 8)),
        deal_id: order.leg.to_string(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    };
    // The replay starts OWNER at nonce zero; all preceding calls in this scenario come from OWNER.
    let log = &source["logs"][0];
    let nonce: U64 = serde_json::from_value(log["transactionIndex"].clone()).unwrap();
    let marker = PendingRef {
        nonce: Some(nonce.to()),
        venue_ref: Some(log["transactionHash"].as_str().unwrap().into()),
        parse: Some(
            serde_json::to_value(Marker {
                order: order.clone(),
                key: key.clone(),
                account: "base-replay".into(),
                decs: (8, 6),
                channels: vec![],
                outer: true,
            })
            .unwrap(),
        ),
        ..Default::default()
    };
    let dir = std::env::temp_dir().join(format!(
        "hanji-{}",
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("state.sqlite");
    {
        let db = Db::open(&path).unwrap();
        intent::scope(
            &db,
            &key,
            intent::Request::Order(Box::new(req.clone())),
            async {
                assert_eq!(intent::current_key().as_deref(), Some(key.as_str()));
                intent::before_send(&marker).await.unwrap();
            },
        )
        .await;
    }
    let db = Db::open(&path).unwrap();
    let mut competing = marker.clone();
    competing.venue_ref = Some(
        v["evidence"][1]["logs"][0]["transactionHash"]
            .as_str()
            .unwrap()
            .into(),
    );
    let refusal = intent::scope(
        &db,
        &key,
        intent::Request::Order(Box::new(req)),
        intent::before_send(&competing),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refusal.code,
        crate::gateway::errors::ErrorCode::OutcomeUnknown
    );
    let loaded = intent::load(&db, &key).await.unwrap().unwrap().lookup;
    assert_eq!(
        (loaded.venue_ref, loaded.nonce, loaded.parse),
        (marker.venue_ref, marker.nonce, marker.parse)
    );
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn archive_fill_requires_one_executor_event_and_each_actual_wallet_movement() {
    use super::{
        recovery::fill,
        wire::{Filled, Proof, executeExactCall},
    };
    use alloy::{
        rpc::types::Log,
        sol_types::{SolCall, SolEvent},
    };
    use alloy_primitives::{B256, Bytes};
    let archive: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/first_run_dex_2026-11-26/hanji_executor_receipts.json"
    ))
    .unwrap();
    assert_eq!(
        archive["runtime_keccak"],
        include_str!("runtime.txt").trim()
    );
    let cases = archive["evidence"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    for (i, row) in cases.iter().enumerate() {
        let p: Proof = serde_json::from_value(row["order"].clone()).unwrap();
        let logs: Vec<Log> = serde_json::from_value(row["logs"].clone()).unwrap();
        let value: Bytes = serde_json::from_value(row["return_data"].clone()).unwrap();
        let actual = executeExactCall::abi_decode_returns(&value).unwrap();
        assert_eq!(fill(&p, &logs), Some((actual.spent, actual.received)));
        if i == 0 {
            assert!(p.budget > actual.spent);
        }
        let mut wrong = p.clone();
        wrong.leg = B256::ZERO;
        assert!(fill(&wrong, &logs).is_none());
        wrong = p.clone();
        wrong.payer = p.executor;
        assert!(fill(&wrong, &logs).is_none());
        let event = logs
            .iter()
            .find(|l| l.topics().first() == Some(&Filled::SIGNATURE_HASH))
            .unwrap();
        assert!(fill(&p, std::slice::from_ref(event)).is_none());
        let mut doubled = logs.clone();
        doubled.push(event.clone());
        assert!(fill(&p, &doubled).is_none());
        let remaining = logs
            .iter()
            .filter(|l| l.address() != p.output)
            .cloned()
            .collect::<Vec<_>>();
        assert!(fill(&p, &remaining).is_none());
    }
}
#[test]
fn baseline_with_an_approval_stays_a_priced_candidate() {
    let archive: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/first_run_dex_2026-11-26/hanji_base.json"
    ))
    .unwrap();
    let market = &archive["markets"][0];
    let token = &market["registry"]["baseToken"];
    let fill = &market["fills"][0];
    let qty = Decimal::new(fill["received_x"].as_i64().unwrap(), 8);
    let spent = Decimal::new(fill["debited_y"].as_i64().unwrap(), 6);
    let mut q = Quote {
        venue: VenueId("base_dex".into()),
        asset: Asset {
            ticker: token["symbol"].as_str().unwrap().into(),
            contract: Some(token["contractAddress"].as_str().unwrap().parse().unwrap()),
            chain: Some(ChainId("base".into())),
        },
        side: Side::Buy,
        qty,
        fillable_qty: qty,
        avg_price: spent / qty,
        costs: vec![],
        at: chrono::Utc::now(),
        signal_route: None,
        pick: None,
        route: Some(DexRoute {
            mode: RouteMode::Direct,
            legs: vec![],
            block: archive["block"].as_u64().unwrap(),
            gas_units: 0,
            executable: true,
            exec_note: None,
        }),
        cash: crate::core::types::Cash::Base,
        raw: None,
    };
    assert!(eligible_baseline(&q, qty, true));
    q.costs
        .push(Cost::new(CostKind::ApproveGas, Decimal::ZERO, "ETH", false));
    // Газ разрешения — расход: базовая котировка остаётся кандидатом и сравнивается с Hanji по цене.
    assert!(eligible_baseline(&q, qty, true));
    let from_helper = market["asks"][0][0].as_u64().unwrap() as u128;
    let actual_limit = 60231; // CI 45876356432, contract_ask, тот же рынок и блок.
    assert!(from_helper < actual_limit);
    assert!(
        limit_price(from_helper, U256::from(1_000_000_000_000_000u64), true).unwrap()
            >= actual_limit
    );
    assert!(limit_price(from_helper, U256::ZERO, true).unwrap() < actual_limit);
}

#[test]
fn recorded_caps_emit_whole_fills_for_both_assets_and_none_on_the_empty_book() {
    use super::{Level, Side as BookSide, Units};
    let data: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/first_run_dex_2026-11-26/hanji_base.json"
    )).unwrap();
    let n = |v: &Value| U256::from(v.as_u64().unwrap());
    let level = |v: &Value| Level {
        price: u128::from(v[0].as_u64().unwrap()),
        shares: u128::from(v[1].as_u64().unwrap()),
    };
    let mut checked = 0;
    let mut empty = 0;
    for m in data["markets"].as_array().unwrap() {
        let units = Units {
            x: n(&m["scale"][0]),
            y: n(&m["scale"][1]),
            fee_rate: u128::from(m["fee_rates"][1].as_u64().unwrap())
                + u128::from(m["fee_rates"][3].as_u64().unwrap()),
        };
        let asks: Vec<_> = m["asks"].as_array().unwrap().iter().map(level).collect();
        let bids: Vec<_> = m["bids"].as_array().unwrap().iter().map(level).collect();
        if asks.is_empty() {
            assert!(bids.is_empty());
            assert_eq!(m["registry"]["baseToken"]["symbol"], "SNDKc");
            for (dir, levels) in [(BookSide::BuyX, &asks), (BookSide::SellX, &bids)] {
                for x in [true, false] {
                    assert!(units.quantity_points(levels, dir, units.x, x).unwrap().is_empty());
                }
            }
            empty += 1;
        }
        if !asks.is_empty() {
            let visible: U256 = asks.iter().map(|l| U256::from(l.shares) * units.x).sum();
            let over_depth = units.quantity_points(&asks, BookSide::BuyX, visible + units.x, true).unwrap();
            assert_eq!(over_depth.last(), Some(&visible));
        }
        for f in m["fills"].as_array().unwrap() {
            // Вторая нога использует bid после первой покупки, как в снимке балансов кошелька.
            let bid_after = [level(&f["bid_after"])];
            for (dir, levels, cap, x, net) in [
                (BookSide::BuyX, asks.as_slice(), n(&f["budget_y"]), false, n(&f["debited_y"])),
                (BookSide::BuyX, asks.as_slice(), n(&f["received_x"]), true, n(&f["received_x"])),
                (BookSide::SellX, &bid_after[..], n(&f["received_y"]), false, n(&f["received_y"])),
                (BookSide::SellX, &bid_after[..], n(&f["debited_x"]), true, n(&f["debited_x"])),
            ] {
                let points = units.quantity_points(levels, dir, cap, x).unwrap();
                assert_eq!(points.last(), Some(&net));
                let qty_is_output = x == (dir == BookSide::BuyX);
                let fill = units.exact_quantity(levels, dir, net, qty_is_output).unwrap();
                assert_eq!(if qty_is_output { fill.received } else { fill.spent }, net);
                assert!(units.quantity_points(levels, dir, net - U256::ONE, x).unwrap()
                    .iter().all(|smaller| *smaller < net));
            }
            checked += 1;
        }
    }
    assert_eq!((checked, empty), (14, 1));
}

/// Решение 770: ордер Hanji ИСПОЛНЕН и был за расчётную монету, новый запрос сделки — за другую валюту: второй продажи нет, факт — в валюте ордера. Кошелёк,
/// ордер и ответы узла СОСТАВЛЕНЫ: ключа записанного кошелька нет.
#[tokio::test]
async fn filled_order_is_given_in_its_own_currency() {
    use super::{execute::{Marker, key, prior}, wire::{Filled, Proof}};
    use crate::{
        core::types::{Cash, OwnPx, TradeRequest},
        gateway::{pending::PendingRef, settlement_intent as intent},
        secrets::crypto::KdfParams,
        settings::scope::Scope,
        venues::bsc_dex::{hashflow::recovery_tests::{directory, parts}, node::abi::IERC20, wallet::signer},
    };
    use alloy::sol_types::SolEvent;
    use alloy_primitives::{Address, B256, keccak256};
    use axum::{Json, Router, routing::post};
    use serde_json::json;
    use zeroize::Zeroizing;
    let dir = directory("hanji-paid", 8453);
    let mut p = parts(&dir, 8453, Address::ZERO).await;
    let (pw, kdf) = (|| Zeroizing::new("pw".to_string()), KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 });
    p.ctx.vault.create(pw(), kdf).await.unwrap();
    // Ключ из примера EIP-155 (https://eips.ethereum.org/EIPS/eip-155).
    p.ctx.vault.change(pw(), "wallet.w1.key", Some(Zeroizing::new("46".repeat(32))), kdf).await.unwrap();
    p.ctx.settings.accounts().add("w1", "w1", "wallet.w1.key", "base_dex:w1", "тест").await.unwrap();
    p.ctx = p.ctx.with_account("w1");
    let own = Scope::Venue(p.ctx.place.id.to_string());
    let set = async |key: &str, scope: Scope, value: Value| p.ctx.settings.set(key, scope, Some(value), "тест").await.unwrap();
    set("dex.evm_chain_id", own.clone(), json!(8453)).await;
    set("dex.chain", own.clone(), json!("base")).await;
    let payer = signer::address(&p.ctx).unwrap();
    let at = |n: u8| Address::repeat_byte(n);
    let (coin, usdc, one) = (at(0x11), at(0x22), U256::from(100_000_000u64));
    let r = TradeRequest {
        venue: p.ctx.venue(), asset: Asset { chain: None, ticker: "cbBTC".into(), contract: Some(coin) }, side: Side::Sell, qty: Decimal::ONE,
        worst_price: OwnPx::for_test(Decimal::ONE), deal_id: "hanji-filled".into(), route: None, exit_position: false, remeasure: None, cash: Cash::Base, client_id: None,
    };
    let k = key(&p, &r).unwrap();
    let got = U256::from(50_000_000u64);
    let order = Proof {
        executor: at(0x33), payer, market: at(0x44), input: coin, output: usdc, budget: one, max_unspent: U256::ZERO, min_received: got, max_received: got, price: 1,
        max_commission: 10, deadline: u64::MAX, leg: keccak256(k.as_bytes()),
    };
    let (hash, block_hash) = (B256::repeat_byte(0x72), B256::repeat_byte(0x73));
    let fill = Filled { payer, operationId: order.leg, market: order.market, input: coin, output: usdc, spent: one, received: got, feeUnits: 1 }.encode_log_data();
    let pay = |from: Address, to: Address, value: U256| IERC20::Transfer { from, to, value }.encode_log_data();
    let events = [(coin, pay(payer, order.market, one)), (usdc, pay(order.market, payer, got)), (order.executor, fill)];
    let logs: Vec<Value> = events.iter().enumerate().map(|(i, (at, x))| json!({"address": at, "topics": x.topics(), "data": x.data, "blockNumber": "0x64", "blockHash": block_hash,
        "transactionHash": hash, "transactionIndex": "0x0", "logIndex": format!("{i:#x}"), "removed": false})).collect();
    let (input, executor) = (order.data().unwrap(), order.executor);
    let answer = move |Json(q): Json<Value>| {
        let (logs, input) = (logs.clone(), input.clone());
        async move {
            let result = match q["method"].as_str().unwrap() {
                "eth_chainId" => json!("0x2105"),
                "eth_blockNumber" => json!("0x6e"),
                "eth_getBlockByNumber" => json!({"hash": block_hash, "number": "0x64", "transactions": [hash]}),
                "eth_getTransactionByHash" => json!({"hash": hash, "blockHash": block_hash, "nonce": "0x5", "from": payer, "to": executor, "input": input, "value": "0x0"}),
                "eth_getTransactionReceipt" => json!({"transactionHash": hash, "blockHash": block_hash, "blockNumber": "0x64", "transactionIndex": "0x0", "status": "0x1",
                    "from": payer, "to": executor, "gasUsed": "0x5208", "effectiveGasPrice": "0x1", "l1Fee": "0x0", "logs": logs}),
                x => panic!("лишний запрос {x}"),
            };
            Json(json!({"jsonrpc": "2.0", "id": q["id"], "result": result}))
        }
    };
    let sock = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", sock.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(sock, Router::new().route("/", post(answer))).await.unwrap() });
    for (key, value) in [("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(1000)), ("send.deposit_confirmations", json!(1)), ("dex.gas_ticker", json!("ETH"))] {
        set(key, own.clone(), value).await;
    }
    for (key, value) in [("http.timeout_ms", 3000), ("http.body_idle_ms", 5000), ("http.total_ms", 8000), ("http.max_body_bytes", 2_000_000)] {
        set(key, Scope::Global, json!(value)).await;
    }
    let marker = Marker { order, key: k.clone(), account: p.ctx.account.clone().unwrap(), decs: (8, 6), channels: vec!["base".into()], outer: false };
    let lookup = PendingRef { nonce: Some(5), venue_ref: Some(hash.to_string()), parse: Some(serde_json::to_value(marker).unwrap()), ..Default::default() };
    intent::scope(p.ctx.journal.db(), &k, intent::Request::Order(Box::new(r.clone())), intent::before_send(&lookup)).await.unwrap();
    let other = Cash::Token(Box::new(("X".into(), at(7))));
    let done = prior(&p, &TradeRequest { cash: other, ..r }).await.unwrap().unwrap();
    assert_eq!((done.filled_qty, done.avg_price, done.venue_ref.clone()), (Decimal::ONE, Decimal::from(50), hash.to_string()));
    assert!(done.request.cash.is_base(), "{:?}", done.request.cash);
}
