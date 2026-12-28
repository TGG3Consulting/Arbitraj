//! Файл: tests/kyber_swap_unknown_611.rs
//! Что проверяет: решение 611 — своп через KyberSwap (venues/kyberswap/trade.rs execute), который узел мог принять, —
//! «исход неизвестен» с хешем, и второго свопа нет. Локальный узел JSON-RPC — tests/kyber_611_common:
//! - ответ на отправку оборван, HTTP 502, квитанции к сроку нет — OutcomeUnknown; правило шлюза не повторяет, «лучший из двух»
//!   (best_of/trade.rs pre_send) своим маршрутом не досылает;
//! - «already known», незнакомый текст узла и «nonce too low» (номер могла занять эта же транзакция) — тоже неизвестен;
//! - явный отказ со своим кодом (нехватка средств, underpriced) — прежний код без факта транзакции: своп не ушёл;
//! - «чем найти» из такой ошибки хватает, чтобы бот сам взял факт из квитанции (exec/swap_rebuild.rs) — на настоящей
//!   квитанции BSC (tests/data/receipts_2026-10-25, tx 0x6fa1…: ушло 400 токена 0x63d1…, пришло 12 USDT; кошелёк и стороны —
//!   взгляд теста на неё, как в tests/bsc_dex_swap_resolve.rs).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::{kyberswap, bsc_dex}, arb::gateway, tests/kyber_611_common.

mod kyber_611_common;

use std::sync::atomic::Ordering;

use alloy_primitives::{Address, B256, Bytes, U256, address};
use arb::core::types::{Asset, Quote, Side, TradeRequest, TradeStatus, VenueId};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::rules::retry_allowed;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::best_of::trade::pre_send;
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use arb::venues::bsc_dex::exec::swap_ctx::{self, SwapCtx};
use arb::venues::bsc_dex::exec::swap_rebuild::rebuild;
use arb::venues::bsc_dex::send::receipt::Receipt;
use arb::venues::kyberswap::state::Parts;
use arb::venues::kyberswap::{rest::Built, trade, trade_prep::Prepared};
use kyber_611_common::{Node, USDT, parts};
use rust_decimal::Decimal;

const WALLET: Address = address!("0xb9e606aee813ad7e99670066185792ef4f7a027d");
const COIN: Address = address!("0x63d1eacebb70bbbf0641e7c88e9099301bba3688");
const ROUTER: Address = address!("0x6131b5fae19ea4f9d964eac0408e4408b66337b5");

/// Продажа 400 монет (как в записи квитанции).
fn request() -> TradeRequest {
    TradeRequest {
        venue: VenueId("bsc_dex".into()),
        asset: Asset { chain: None, ticker: "COIN".into(), contract: Some(COIN) },
        side: Side::Sell,
        qty: Decimal::from(400),
        worst_price: arb::core::types::OwnPx::for_test(Decimal::new(1, 2)),
        deal_id: "k611COIN".into(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

/// Подготовленный своп: маршрут и суммы — параметр теста.
fn prepared() -> Prepared {
    let req = request();
    let wei = |n: u64| U256::from(n) * U256::from(10u64).pow(U256::from(18u8));
    Prepared {
        coin: COIN,
        usdt: USDT,
        decs: (18, 18),
        token_in: COIN,
        token_out: USDT,
        wallet: WALLET,
        slippage: 10,
        built: Built {
            data: Bytes::from(vec![1, 2, 3, 4]),
            router: ROUTER,
            value: U256::ZERO,
            amount_in: wei(400),
            amount_out: wei(12),
        },
        view: Quote {
            venue: req.venue,
            asset: req.asset,
            side: req.side,
            qty: req.qty,
            fillable_qty: req.qty,
            avg_price: Decimal::new(3, 2),
            costs: vec![],
            route: None,
            signal_route: None,
            pick: None,
            at: chrono::Utc::now(),
            cash: arb::core::types::Cash::Base,
            raw: None,
        },
    }
}

/// Своп на узле. Возвращает: ошибку, сколько раз узел просили отправить транзакцию, состояние.
async fn swap(mode: Node) -> (GatewayError, usize, Parts) {
    let (p, sent) = parts(mode).await;
    match trade::execute(&p, request(), prepared()).await {
        Ok(t) => panic!("{mode:?}: ждали ошибку, а {t:?}"),
        Err(e) => (e, sent.load(Ordering::SeqCst), p),
    }
}

#[tokio::test]
async fn swap_that_may_have_left_is_not_sent_twice() {
    for mode in [
        Node::Accepts,
        Node::Drops,
        Node::Http502,
        Node::Refuses("already known"),
        Node::Refuses("nonce too low"),
        Node::Refuses("незнакомый текст узла"),
    ] {
        let (e, sent, _) = swap(mode).await;
        assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{mode:?}: {}", e.message);
        let tx = e.tx.as_deref().expect("хеш в ошибке");
        assert!(e.message.contains(&tx.hash.to_string()), "{mode:?}: {}", e.message);
        assert!(!retry_allowed(e.code), "{mode:?}: правило шлюза не повторяет");
        assert!(!pre_send(e.code, e.tx.is_some()), "{mode:?}: свой маршрут вслед не уходит");
        assert_eq!(sent, 1, "{mode:?}: одна отправка");
    }
}

#[tokio::test]
async fn explicit_refusal_stays_refusal() {
    for (text, code) in [
        ("insufficient funds for gas * price + value", ErrorCode::InsufficientBalance),
        ("replacement transaction underpriced", ErrorCode::GasBelowChannelMin),
        ("nonce too low, номер занят", ErrorCode::NonceConflict),
    ] {
        let taken = code == ErrorCode::NonceConflict;
        let mode = if taken { Node::Taken { mined: false } } else { Node::Refuses(text) };
        let (e, sent, _) = swap(mode).await;
        assert_eq!((e.code, e.tx.is_none(), e.pending.is_none(), sent), (code, true, true, 1), "{text}: {}", e.message);
    }
}

/// Окружение bsc_dex на тех же настройках и журнале (rebuild берёт из него только тексты ошибок и тикер газа).
async fn dex(p: &Parts) -> Ctx {
    let k = &p.ctx;
    let at = Scope::Venue("bsc_dex".into());
    let gas = Some(serde_json::json!("BNB"));
    k.settings.set("dex.gas_ticker", at, gas, "тест").await.unwrap();
    Ctx {
        raw: k.raw.clone(),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: Place::BSC,
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings: k.settings.clone(),
        vault: k.vault.clone(),
        http: k.http.clone(),
        journal: k.journal.clone(),
    }
}

#[tokio::test]
async fn bot_finds_the_swap_by_hash_itself() {
    let (e, _, p) = swap(Node::Drops).await;
    let hash = e.tx.as_deref().unwrap().hash;
    // Как в «лучшем из двух»: причина выбора дописывается, контекст остаётся.
    let e = swap_ctx::best_of(e, "KyberSwap лучше");
    let found = e.pending.as_deref().expect("чем найти");
    assert_eq!(found.venue_ref.as_deref(), Some(hash.to_string().as_str()));
    assert!(found.nonce.is_some());
    let c = SwapCtx::of(found).unwrap();
    assert!(c.complete(), "иначе исход выяснял бы человек");
    // Квитанция из записи: своп вошёл в блок позже.
    let text = std::fs::read_to_string("tests/data/receipts_2026-10-25/responses.json").unwrap();
    let rec: serde_json::Value = serde_json::from_str(&text).unwrap();
    let r: Receipt = serde_json::from_value(rec["results"][2]["response"]["result"][1].clone()).unwrap();
    let mined: B256 = r.transaction_hash.unwrap();
    let t = rebuild(&dex(&p).await, request(), &c, mined, r).unwrap();
    assert_eq!((t.filled_qty, t.avg_price), (Decimal::from(400), Decimal::new(3, 2)));
    assert_eq!(t.status, TradeStatus::Filled);
    assert!(t.executor.unwrap().starts_with("KyberSwap"));
}
