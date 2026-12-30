//! О-49. Настройки, повтор обычным маршрутом и восстановление после открытия реального файла учёта.
use super::{ledger, lifecycle_tests::marker, market, recovery::prior};
use crate::{
    core::types::{DexRoute, RouteMode, Side, TradeRequest},
    gateway::{errors::ErrorCode, settlement_intent as intent},
    settings::scope::Scope,
    storage::ledger_db::count_io,
    venues::bsc_dex::{
        hashflow::recovery_tests::{directory, parts},
        parts::Parts,
    },
};
use alloy_primitives::B256;
use rust_decimal::Decimal;
use serde_json::{Value, json};

async fn set(p: &Parts, key: &str, value: Value) {
    p.ctx
        .settings
        .set(
            key,
            Scope::Venue(p.ctx.place.id.to_string()),
            Some(value),
            "test",
        )
        .await
        .unwrap();
}
fn request(p: &Parts, m: &ledger::Marker) -> TradeRequest {
    TradeRequest {
        venue: p.ctx.venue(),
        asset: crate::core::types::Asset {
            chain: None,
            contract: Some(m.ticket.req.input),
            ticker: "GOOGLc".into(),
        },
        side: Side::Sell,
        qty: Decimal::ONE,
        worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: "order-49".into(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    }
}
fn relay() -> DexRoute {
    DexRoute {
        mode: RouteMode::PancakeX(Some(B256::repeat_byte(1))),
        legs: vec![],
        block: 0,
        gas_units: 0,
        executable: true,
        exec_note: Some(market::LABEL.into()),
    }
}

#[tokio::test]
async fn disabled_channel_and_foreign_contracts_never_touch_sqlite() {
    let m = marker();
    let dir = directory("pancakex-prior", 56);
    let p = parts(&dir, 56, m.ticket.req.owner).await;
    set(&p, "dex.evm_chain_id", json!(56)).await;
    let profiles: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/first_run_dex_2026-11-26/pancakex_profiles.json"
    ))
    .unwrap();
    set(
        &p,
        "pancakex.contracts",
        profiles["base"]["contracts"].clone(),
    )
    .await;
    for enabled in [false, true] {
        set(&p, "pancakex.trading", json!(enabled)).await;
        let mut r = request(&p, &m);
        for route in [None, Some(relay())] {
            r.route = route;
            let (found, io) = count_io(prior(&p, &r)).await;
            assert!(found.unwrap().is_none());
            assert_eq!(io, (0, 0));
        }
    }
}

#[tokio::test]
async fn disabled_channel_keeps_the_previous_signature_after_restart() {
    let mut m = marker();
    let owner = m.ticket.req.owner;
    let dir = directory("pancakex-restart", 8453);
    {
        let p = parts(&dir, 8453, owner).await;
        set(&p, "dex.evm_chain_id", json!(8453)).await;
        let profiles: Value = serde_json::from_str(include_str!(
            "../../../../tests/data/first_run_dex_2026-11-26/pancakex_profiles.json"
        ))
        .unwrap();
        set(
            &p,
            "pancakex.contracts",
            profiles["base"]["contracts"].clone(),
        )
        .await;
        set(&p, "pancakex.trading", json!(false)).await;
        let mut disabled = request(&p, &m);
        disabled.route = Some(relay());
        let (result, io) = count_io(prior(&p, &disabled)).await;
        assert!(result.unwrap().is_none());
        assert_eq!(io, (0, 0));
        set(&p, "pancakex.trading", json!(true)).await;
        let mut r = request(&p, &m);
        m.account = p.ctx.account.clone().unwrap();
        m.key = ledger::identity(&p.ctx, &r).unwrap();
        let db = p.ctx.journal.db();
        let writing = db.ledger().orders.pancakex.begin(8453, &m.key).unwrap();
        // Конкурентная попытка не может увидеть ещё не записанное поручение как свободное.
        assert_eq!(
            prior(&p, &r).await.unwrap_err().code,
            ErrorCode::OutcomeUnknown
        );
        intent::scope(
            db,
            &m.key,
            intent::Request::Order(Box::new(r.clone())),
            intent::before_send(&m.pending()),
        )
        .await
        .unwrap();
        writing.recorded();
        assert!(m.reserve(db, &m.terms().unwrap()).await.unwrap());
        set(&p, "pancakex.trading", json!(false)).await;
        set(&p, "pancakex.contracts", json!([])).await;
        // Новый объём с тем же идентификатором обязан вернуть маркер исходного заказа.
        r.qty += Decimal::ONE;
        assert_eq!(
            prior(&p, &r).await.unwrap_err().pending.as_deref(),
            Some(&m.pending())
        );
    }
    let p = parts(&dir, 8453, owner).await;
    let mut r = request(&p, &m);
    r.qty += Decimal::ONE;
    assert_eq!(
        prior(&p, &r).await.unwrap_err().pending.as_deref(),
        Some(&m.pending())
    );
    r.deal_id.push_str("-other");
    let (found, io) = count_io(prior(&p, &r)).await;
    assert!(found.unwrap().is_none());
    assert_eq!(io, (0, 0));
}

/// Решение 770: записанный ордер был за расчётную монету, новый запрос — за другую валюту. Поручение узнано, итог — в валюте ордера.
#[tokio::test]
async fn fact_is_in_the_currency_of_the_recorded_order() {
    let mut m = marker();
    let dir = directory("pancakex-paid", 8453);
    let p = parts(&dir, 8453, m.ticket.req.owner).await;
    set(&p, "dex.evm_chain_id", json!(8453)).await;
    let r = request(&p, &m);
    m.key = ledger::identity(&p.ctx, &r).unwrap();
    m.account = p.ctx.account.clone().unwrap();
    let db = p.ctx.journal.db();
    let writing = db.ledger().orders.pancakex.begin(8453, &m.key).unwrap();
    let order = intent::Request::Order(Box::new(r.clone()));
    intent::scope(db, &m.key, order, intent::before_send(&m.pending())).await.unwrap();
    writing.recorded();
    // Nonce подписи занял другой денежный шаг: этот ордер не исполнен, узел не нужен.
    let mut rival = m.clone();
    rival.key.push('B');
    assert!(rival.reserve(db, &m.terms().unwrap()).await.unwrap());
    let other = crate::core::types::Cash::Token(Box::new(("X".into(), alloy_primitives::Address::repeat_byte(7))));
    let done = prior(&p, &TradeRequest { cash: other, ..r }).await.unwrap().unwrap();
    assert!(done.filled_qty.is_zero() && done.request.cash.is_base(), "{:?}", done.request.cash);
}

#[tokio::test]
async fn damaged_permit_isolated_from_bsc_and_new_signatures() {
    let mut m = marker();
    let dir = directory("pancakex-damaged", 8453);
    {
        let p = parts(&dir, 8453, m.ticket.req.owner).await;
        set(&p, "dex.evm_chain_id", json!(8453)).await;
        let r = request(&p, &m);
        m.key = ledger::identity(&p.ctx, &r).unwrap();
        m.account = p.ctx.account.clone().unwrap();
        let db = p.ctx.journal.db();
        intent::scope(
            db,
            &m.key,
            intent::Request::Order(Box::new(r)),
            intent::before_send(&m.pending()),
        )
        .await
        .unwrap();
        assert!(m.reserve(db, &m.terms().unwrap()).await.unwrap());
        db.ledger()
            .write(|c| {
                c.execute(
                    "UPDATE core_state SET body='damaged' WHERE kind='pancakex_permit'",
                    [],
                )
            })
            .await
            .unwrap();
    }
    {
        let p = parts(&dir, 8453, m.ticket.req.owner).await;
        let unresolved = prior(&p, &request(&p, &m)).await.unwrap_err();
        assert_eq!(unresolved.code, ErrorCode::OutcomeUnknown);
        assert_eq!(unresolved.pending.as_deref(), Some(&m.pending()));
    }
    let p = parts(&dir, 56, m.ticket.req.owner).await;
    set(&p, "dex.evm_chain_id", json!(56)).await;
    let (result, io) = count_io(prior(&p, &request(&p, &m))).await;
    assert!(result.unwrap().is_none());
    assert_eq!(io, (0, 0));
    let index = &p.ctx.journal.db().ledger().orders.pancakex;
    assert!(index.begin(8453, "new").is_none());
    assert!(index.begin(1, "other").is_some());
    drop(p);
    let offline = crate::storage::db::Db::open_existing(&dir.join("state.sqlite"), false).unwrap();
    assert!(
        offline
            .ledger()
            .orders.pancakex
            .begin(8453, "new")
            .is_none()
    );
}

#[tokio::test]
async fn ordinary_trade_future_excludes_rpc_and_receipt_state() {
    // Измеряем конкретные типы без конструирования или опроса сетевых операций.
    fn bytes<F: Future>(_: impl FnOnce() -> F) -> usize {
        std::mem::size_of::<F>()
    }

    let m = marker();
    let dir = directory("pancakex-size", 8453);
    let p = parts(&dir, 8453, m.ticket.req.owner).await;
    let r = request(&p, &m);
    let terms = m.terms().unwrap();
    let pending = m.pending();
    let h = crate::venues::bsc_dex::quote::white_state::Head {
        hash: m.anchor,
        number: alloy_primitives::U64::from(m.start),
        timestamp: alloy_primitives::U64::ZERO,
    };
    let hot = bytes(|| prior(&p, &r));
    let recovery = bytes(|| super::recovery::reconcile(&p, r.clone(), &pending));
    let scan = bytes(|| super::history::scan(&p.ctx, &m, &terms, h));
    let paid = bytes(|| super::result::paid(&p, r.clone(), &m, &terms, m.anchor));
    let profile = bytes(|| {
        m.ticket
            .cfg
            .p
            .check(&p.ctx, h, &m.ticket.offer.version, terms.roles.reactor)
    });
    let sizes =
        json!({"prior":hot, "reconcile":recovery,"history":scan,"receipt":paid,"roles":profile});
    if let Some(path) = std::env::var_os("ARB_PANCAKEX_FUTURE_SIZES") {
        std::fs::write(path, sizes.to_string()).unwrap();
    }
    assert!(hot < 1024 && hot < scan && hot < paid, "{sizes}");
}

#[path = "route_archive_tests.rs"]
mod route_archive_tests;

/// То же, ордер ИСПОЛНЕН: новый запрос за другую валюту второй раз не продаёт и получает факт в валюте ордера. Ордер — записанный; исполнение, код контрактов и
/// ответы узла СОСТАВЛЕНЫ по событиям реактора (cash.rs): записи исполнения нашего ордера нет.
#[tokio::test]
async fn filled_order_is_given_in_its_own_currency() {
    use super::{assets::AssetCode, cash::{Delivery, Fill, FillData}, profile::Role};
    use crate::venues::bsc_dex::node::abi::IERC20;
    use alloy::sol_types::SolEvent;
    use alloy_primitives::{Address, U256, keccak256};
    use axum::{Json, Router, routing::post};
    let mut m = marker();
    let runtime = keccak256([0x60]);
    let (input, output) = (m.ticket.req.input, m.ticket.req.output);
    let exact = |address| AssetCode::Exact(Role { address, runtime });
    (m.ticket.cfg.input, m.ticket.cfg.output) = (exact(input), exact(output));
    let c = &mut m.ticket.cfg.p;
    for role in [&mut c.router, &mut c.implementation, &mut c.permit, &mut c.v1, &mut c.v3] {
        role.runtime = runtime;
    }
    let (router, implementation, permit, v1) = (c.router.address, c.implementation.address, c.permit.address, c.v1.address);
    let (t, owner, filler) = (m.terms().unwrap(), m.ticket.req.owner, Address::repeat_byte(0xf1));
    let (hash, block) = (B256::repeat_byte(0x71), 105u64);
    let id = |n: u64| if n == 99 { B256::repeat_byte(7) } else { keccak256(format!("pcsx-paid-{n}")) };
    let pay = |token: Address, from: Address, to: Address, value: U256| (token, IERC20::Transfer { from, to, value }.encode_log_data());
    let outputs = vec![Delivery { token: output, amount: t.quoted_output, recipient: owner }];
    let events = [
        (router, Fill { orderHash: t.order_hash, filler, swapper: owner, nonce: t.nonce }.encode_log_data()),
        pay(input, owner, filler, t.maximum_input),
        pay(output, filler, owner, t.quoted_output),
        (router, FillData { orderHash: t.order_hash, inputToken: input, inputAmount: t.maximum_input, outputs }.encode_log_data()),
    ];
    let logs: Vec<Value> = events.iter().enumerate().map(|(i, (at, x))| json!({"address": at, "topics": x.topics(), "data": x.data, "blockNumber": format!("{block:#x}"),
        "blockHash": id(block), "transactionHash": hash, "transactionIndex": "0x0", "logIndex": format!("{i:#x}"), "removed": false})).collect();
    let profiles: Value = serde_json::from_str(include_str!("../../../../tests/data/first_run_dex_2026-11-26/pancakex_profiles.json")).unwrap();
    let domain = profiles["base"]["permit_domain"].clone();
    let time = t.deadline - 60;
    let one = move |q: &Value| {
        let p = &q["params"];
        let result = match q["method"].as_str().unwrap() {
            "eth_chainId" => json!("0x2105"),
            "eth_blockNumber" => json!("0x6e"),
            "eth_getBlockByNumber" => {
                let n = p[0].as_str().and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()).unwrap_or(110);
                json!({"hash": id(n), "number": format!("{n:#x}"), "timestamp": format!("{time:#x}"), "parentHash": id(n - 1), "transactions": [hash]})
            }
            "eth_getCode" => json!("0x60"),
            "eth_getStorageAt" if p[0] == json!(router) => json!(implementation.into_word()),
            "eth_getStorageAt" => json!(B256::ZERO),
            // Роли роутера и Permit2 — по первым байтам вызова.
            "eth_call" => {
                let data = p[0]["data"].as_str().unwrap().to_string();
                let is = |name: &str| data.starts_with(&alloy_primitives::hex::encode_prefixed(&keccak256(name)[..4]));
                if is("DOMAIN_SEPARATOR()") {
                    domain.clone()
                } else if is("permit2()") {
                    json!(permit.into_word())
                } else if is("exclusiveDutchReactor()") {
                    json!(v1.into_word())
                } else {
                    panic!("лишний вызов {data}")
                }
            }
            "eth_getLogs" if p[0]["topics"][0] == json!(Fill::SIGNATURE_HASH) => json!([logs[0]]),
            "eth_getLogs" => json!([]),
            "eth_getTransactionByHash" => json!({"hash": hash, "from": filler, "blockHash": id(block), "nonce": "0x1"}),
            "eth_getTransactionReceipt" => json!({"transactionHash": hash, "blockHash": id(block), "blockNumber": format!("{block:#x}"), "transactionIndex": "0x0",
                "status": "0x1", "from": filler, "to": router, "gasUsed": "0x1", "effectiveGasPrice": "0x1", "l1Fee": "0x0", "logs": logs}),
            x => panic!("лишний запрос {x}"),
        };
        json!({"jsonrpc": "2.0", "id": q["id"], "result": result})
    };
    // Узел бота спрашивает и по одному, и пакетом.
    let answer = move |Json(q): Json<Value>| {
        let out = match &q {
            Value::Array(all) => all.iter().map(&one).collect(),
            q => one(q),
        };
        async move { Json(out) }
    };
    let sock = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", sock.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(sock, Router::new().route("/", post(answer))).await.unwrap() });
    let dir = directory("pancakex-paid-filled", 8453);
    let p = parts(&dir, 8453, owner).await;
    for (key, value) in [("dex.evm_chain_id", json!(8453)), ("dex.chain", json!("base")), ("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(1000)), ("send.deposit_confirmations", json!(1))] {
        set(&p, key, value).await;
    }
    for (key, value) in [("http.timeout_ms", 3000), ("http.body_idle_ms", 5000), ("http.total_ms", 8000), ("http.max_body_bytes", 2_000_000)] {
        p.ctx.settings.set(key, Scope::Global, Some(json!(value)), "test").await.unwrap();
    }
    let r = request(&p, &m);
    (m.key, m.account) = (ledger::identity(&p.ctx, &r).unwrap(), p.ctx.account.clone().unwrap());
    let db = p.ctx.journal.db();
    let writing = db.ledger().orders.pancakex.begin(8453, &m.key).unwrap();
    intent::scope(db, &m.key, intent::Request::Order(Box::new(r.clone())), intent::before_send(&m.pending())).await.unwrap();
    writing.recorded();
    assert!(m.reserve(db, &m.terms().unwrap()).await.unwrap());
    let other = crate::core::types::Cash::Token(Box::new(("X".into(), Address::repeat_byte(7))));
    let done = prior(&p, &TradeRequest { cash: other, ..r }).await.unwrap().unwrap();
    assert!(done.filled_qty > Decimal::ZERO && done.avg_price > Decimal::ZERO && done.request.cash.is_base(), "{:?}", done.request.cash);
    assert_eq!(done.venue_ref, hash.to_string());
}
