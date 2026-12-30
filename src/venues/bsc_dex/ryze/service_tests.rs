//! О-35: архив ответов Router и Relayer, разный смысл 429 отправки и статуса, восстановление без новой подписи.
use super::{
    budget, http, ledger::Marker, relay_tests::limits, wire::executeSwapIntentsCall,
};
use crate::{
    core::types::{Asset, DexRoute, RouteMode, Side, TradeRequest, TradeStatus},
    gateway::settlement_intent as intent,
    settings::scope::Scope,
    venues::bsc_dex::hashflow::recovery_tests::{directory, parts},
};
use alloy::{
    primitives::{B256, Bytes},
    sol_types::SolCall,
};
use axum::{
    Json, Router,
    http::StatusCode,
    routing::{get, post},
};
use rust_decimal::Decimal;
use serde_json::{Value, json};
fn source() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tests/data/first_run_dex_2026-11-26/ryze_service_responses.json"
    ))
    .unwrap()
}

/// О-71, решение 11. Модельный ответ 429 с Retry-After 7 и телом 0xff. Ожидает первой естественной записи Ryze.
#[tokio::test]
async fn modeled_post_429_survives_restart_while_get_429_keeps_original_digest_unresolved() {
    let data = source();
    let real = data["relayer_status"]["body"].clone();
    let digest = real["intent"]["intentId"]
        .as_str()
        .unwrap()
        .parse::<B256>()
        .unwrap();
    let tx = real["intent"]["txHash"]
        .as_str()
        .unwrap()
        .parse::<B256>()
        .unwrap();
    let server = Router::new()
        .route(
            "/status",
            get(move || {
                let r = real.clone();
                async move { Json(r) }
            }),
        )
        .route(
            "/limited",
            post(|| async {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    [("retry-after", "7")],
                    vec![0xff],
                )
            })
            .get(|| async {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    [("retry-after", "7")],
                    vec![0xff],
                )
            }),
        );
    let sock = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = sock.local_addr().unwrap();
    let run = tokio::spawn(async move { axum::serve(sock, server).await.unwrap() });
    let url = |suffix: &str| format!("http://{addr}/{suffix}").parse().unwrap();
    assert!(
        matches!(http::transaction(url("status"),digest,limits()).await,http::Status::Hint(Some(id)) if id==tx)
    );

    let archive = include_bytes!(
        "../../../../tests/data/first_run_dex_2026-11-26/ryze_base_historical_receipts.json.gz"
    );
    let rows: Vec<Value> =
        serde_json::from_reader(flate2::read::GzDecoder::new(archive.as_slice())).unwrap();
    let original = &rows[0]["transaction"];
    let raw: Bytes = original["input"].as_str().unwrap().parse().unwrap();
    let order = executeSwapIntentsCall::abi_decode_validate(&raw)
        .unwrap()
        .signedIntents
        .into_iter()
        .next()
        .unwrap()
        .intent;
    let router = original["to"].as_str().unwrap().parse().unwrap();
    assert_eq!(order.digest(8453, router), digest);
    let who = order.user;
    let dir = directory("ryze-429-recovery", 8453);
    let p = parts(&dir, 8453, who).await;
    p.ctx
        .settings
        .set(
            "dex.evm_chain_id",
            Scope::Venue(p.ctx.place.id.to_string()),
            Some(json!(8453)),
            "test",
        )
        .await
        .unwrap();
    let route = DexRoute {
        mode: RouteMode::Relay(digest),
        legs: vec![],
        block: 0,
        gas_units: 0,
        executable: true,
        exec_note: None,
    };
    let r = TradeRequest {
        venue: p.ctx.venue(),
        asset: Asset {
            chain: None,
            contract: Some(order.tokenOut),
            ticker: "WETH".into(),
        },
        side: Side::Buy,
        qty: Decimal::ONE,
        worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: "ryze-429".into(),
        route: Some(route),
        exit_position: false,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    };
    let m = Marker {
        key: super::ledger::identity(&p.ctx, &r).unwrap(),
        account: p.ctx.account.clone().unwrap(),
        relayer: "https://mainnet.relayer.ryze.pro/api/v1".into(),
        router,
        runtime: B256::ZERO,
        digest,
        tokens: vec![],
        order,
        start: 0,
        start_hash: B256::ZERO,
        decimals: (18, 6),
    };
    let db = p.ctx.journal.db();
    intent::scope(
        db,
        &m.key,
        intent::Request::Order(Box::new(r.clone())),
        intent::before_send(&m.pending()),
    )
    .await
    .unwrap();
    assert!(m.reserve(db).await.unwrap());
    let http::Status::Limited(retry) = http::transaction(url("limited"), digest, limits()).await
    else {
        panic!("expected 429 on status")
    };
    budget::pause(db, retry, None).await.unwrap();
    assert!(!budget::submit_rejected(db, m.claim()).await.unwrap());
    let http::Submit::RateLimited(retry) =
        http::submit_once(url("limited"), digest, Value::Null, limits()).await
    else {
        panic!("expected 429 on submit")
    };
    assert_eq!(retry, Some(7));
    budget::pause(db, retry, Some(m.claim())).await.unwrap();
    drop(p);
    let p = parts(&dir, 8453, who).await;
    assert!(budget::limit(&p.ctx).is_none());
    // Решение 770: новый запрос — за другую валюту, а записанный ордер был за расчётную: итог — в ней.
    let other = crate::core::types::Cash::Token(Box::new(("X".into(), alloy_primitives::Address::repeat_byte(7))));
    let result = super::recovery::prior(&p, &TradeRequest { cash: other, ..r.clone() }).await.unwrap().unwrap();
    assert!(result.request.cash.is_base() && result.venue_ref == digest.to_string());
    for _ in 0..2 {
        let result = super::recovery::prior(&p, &r).await.unwrap().unwrap();
        assert_eq!(result.status, TradeStatus::NotFilled);
        assert_eq!(
            result.request.route.unwrap().exec_note.as_deref(),
            Some(budget::REJECTED)
        );
        assert_eq!(result.filled_qty, Decimal::ZERO);
        assert_eq!(result.venue_ref, digest.to_string());
        assert!(result.request.cash.is_base());
    }
    assert!(m.holder(p.ctx.journal.db()).await.unwrap().is_none());
    run.abort();
}

/// Решение 770: записанный ордер Ryze ИСПОЛНЕН и был за расчётную монету, новый запрос сделки — за другую валюту. Второй покупки нет, факт — в валюте ордера.
/// Транзакция, квитанция и ордер — записанные; код роутера и токенов узла СОСТАВЛЕН.
#[tokio::test]
async fn filled_order_is_given_in_its_own_currency() {
    let archive = include_bytes!("../../../../tests/data/first_run_dex_2026-11-26/ryze_base_historical_receipts.json.gz");
    let rows: Vec<Value> = serde_json::from_reader(flate2::read::GzDecoder::new(archive.as_slice())).unwrap();
    let row = rows[0].clone();
    let raw: Bytes = row["transaction"]["input"].as_str().unwrap().parse().unwrap();
    let order = executeSwapIntentsCall::abi_decode_validate(&raw).unwrap().signedIntents.into_iter().next().unwrap().intent;
    let router: alloy::primitives::Address = row["transaction"]["to"].as_str().unwrap().parse().unwrap();
    let hash: B256 = row["transactionHash"].as_str().unwrap().parse().unwrap();
    let at = |x: &Value| u64::from_str_radix(x.as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
    let (block, index) = (at(&row["receipt"]["blockNumber"]), at(&row["receipt"]["transactionIndex"]) as usize);
    let block_hash: B256 = row["receipt"]["blockHash"].as_str().unwrap().parse().unwrap();
    let code = json!("0x60");
    let answer = move |Json(q): Json<Value>| {
        let row = row.clone();
        let code = code.clone();
        async move {
            let result = match q["method"].as_str().unwrap() {
                "eth_chainId" => json!("0x2105"),
                "eth_blockNumber" => json!(format!("{:#x}", block + 5)),
                "eth_getBlockByNumber" => {
                    let mut all = vec![B256::ZERO; index];
                    all.push(hash);
                    json!({"hash": block_hash, "number": format!("{block:#x}"), "timestamp": "0x1", "transactions": all})
                }
                "eth_getCode" => code,
                "eth_getLogs" => json!(row["receipt"]["logs"].as_array().unwrap().iter().filter(|l| l["address"] == q["params"][0]["address"]).collect::<Vec<_>>()),
                "eth_getTransactionByHash" => {
                    let mut x = row["transaction"].clone();
                    (x["hash"], x["nonce"]) = (json!(hash), json!("0x1"));
                    x
                }
                "eth_getTransactionReceipt" => row["receipt"].clone(),
                x => panic!("лишний запрос {x}"),
            };
            Json(json!({"jsonrpc": "2.0", "id": q["id"], "result": result}))
        }
    };
    let sock = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("http://{}/", sock.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(sock, Router::new().route("/", post(answer))).await.unwrap() });
    let dir = directory("ryze-paid-filled", 8453);
    let p = parts(&dir, 8453, order.user).await;
    let own = Scope::Venue(p.ctx.place.id.to_string());
    for (key, scope, value) in [
        ("dex.evm_chain_id", own.clone(), json!(8453)), ("bsc.node_http_url", own.clone(), json!(url)), ("bsc.node_http_rps", own.clone(), json!(1000)),
        ("send.deposit_confirmations", own.clone(), json!(1)), ("dex.chain", own, json!("base")), ("http.timeout_ms", Scope::Global, json!(3000)), ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(8000)), ("http.max_body_bytes", Scope::Global, json!(2_000_000)),
    ] {
        p.ctx.settings.set(key, scope, Some(value), "test").await.unwrap();
    }
    let digest = order.digest(8453, router);
    let r = TradeRequest {
        venue: p.ctx.venue(), asset: Asset { chain: None, contract: Some(order.tokenOut), ticker: "WETH".into() }, side: Side::Buy, qty: Decimal::ONE,
        worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE), deal_id: "ryze-filled".into(), route: None, exit_position: false, remeasure: None,
        cash: crate::core::types::Cash::Base, client_id: None,
    };
    let runtime = alloy::primitives::keccak256([0x60]);
    let token = |address| super::tokens::Token { address, runtime, proxy: None };
    let m = Marker {
        key: super::ledger::identity(&p.ctx, &r).unwrap(), account: p.ctx.account.clone().unwrap(),
        // Адрес — не https: к серверу Ryze разбор не обращается, исход — только по цепи.
        relayer: "http://127.0.0.1".into(), router, runtime, digest, tokens: vec![token(order.tokenIn), token(order.tokenOut)], order, start: block, start_hash: block_hash,
        decimals: (18, 6),
    };
    let db = p.ctx.journal.db();
    let request = intent::Request::Order(Box::new(r.clone()));
    intent::scope(db, &m.key, request, intent::before_send(&m.pending())).await.unwrap();
    assert!(m.reserve(db).await.unwrap());
    let other = crate::core::types::Cash::Token(Box::new(("X".into(), alloy::primitives::Address::repeat_byte(7))));
    let done = super::recovery::prior(&p, &TradeRequest { cash: other, ..r }).await.unwrap().unwrap();
    assert_eq!((done.status, done.venue_ref), (TradeStatus::Filled, hash.to_string()));
    assert!(done.filled_qty > Decimal::ZERO && done.request.cash.is_base(), "{:?}", done.request.cash);
}
