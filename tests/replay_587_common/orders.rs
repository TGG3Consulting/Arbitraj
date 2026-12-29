//! Файл: tests/replay_587_common/orders.rs
//! Что делает: ответы площадок на вопрос «чем кончилась продажа» из записей, разобранные рабочим кодом адаптеров:
//! - DEX — настоящая квитанция BSC (tests/data/receipts_2026-10-25/responses.json, блок 129702236, tx 0x6fa1…: ушло 400
//!   токена 0x63d1…, пришло 12 USDT), итог строит exec/swap_rebuild.rs по «чем найти» пути обмена; откат — та же квитанция
//!   со статусом 0 (как tests/bsc_dex_swap_resolve.rs);
//! - биржа — формат примера «GET / Order details» документации OKX (tests/okx_order_result.rs), числа — живая продажа JCT
//!   20261108104958308JCT (21943.3 по 0.006248, комиссия 0.1371 USDT): записанного ответа биржи по ордеру продажи в
//!   tests/data нет. Разбор — venues/okx/order_result.rs parse.
//!
//! Кто вызывает: tests/core_sold_late_587.rs.
//! От чего зависит: arb::venues::{bsc_dex, okx}, arb::gateway.

use std::str::FromStr;

use alloy_primitives::{Address, B256, U64, address};
use arb::core::types::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::pending::PendingRef;
use arb::secrets::Vault;
use arb::settings::store::Store;
use arb::storage::{db::Db, journal::Journal, raw_log::RawLog};
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use arb::venues::bsc_dex::exec::swap_ctx::{self, SwapCtx};
use arb::venues::bsc_dex::exec::swap_rebuild::rebuild;
use arb::venues::bsc_dex::send::receipt::Receipt;
use arb::venues::okx::order_result::parse;
use serde_json::{Value, json};
use tokio::sync::broadcast;

const RECEIPTS: &str = "tests/data/receipts_2026-10-25/responses.json";
const WALLET: Address = address!("0xb9e606aee813ad7e99670066185792ef4f7a027d");
const COIN: Address = address!("0x63d1eacebb70bbbf0641e7c88e9099301bba3688");
const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");

/// Ответ на вопрос об ордере.
pub enum Order {
    Says(Box<GatewayResult<Option<TradeResult>>>),
    /// Площадка молчит.
    Silent,
}

impl Order {
    pub fn says(r: GatewayResult<Option<TradeResult>>) -> Self {
        Self::Says(Box::new(r))
    }
}

/// Запрос продажи сделки.
pub fn request(deal: &str, at: &VenueId, asset: &Asset, qty: rust_decimal::Decimal) -> TradeRequest {
    TradeRequest {
        venue: at.clone(),
        asset: asset.clone(),
        side: Side::Sell,
        qty,
        worst_price: arb::core::types::OwnPx::for_test(rust_decimal::Decimal::new(1, 3)),
        deal_id: deal.into(),
        route: None,
        exit_position: true,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

/// Монета записанного обмена.
pub fn dex_coin() -> Asset {
    Asset { chain: None, ticker: "COIN".into(), contract: Some(COIN) }
}

/// Записанная квитанция обмена.
fn receipt() -> (B256, Receipt) {
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(RECEIPTS).unwrap()).unwrap();
    let r = rec["results"][2]["response"]["result"][1].clone();
    let hash = B256::from_str(r["transactionHash"].as_str().unwrap()).unwrap();
    (hash, serde_json::from_value(r).unwrap())
}

/// Ошибка «исход неизвестен» с «чем найти», как у пути обмена DEX.
pub fn dex_unknown() -> GatewayError {
    let chain = ChainTx {
        hash: receipt().0,
        nonce: 41,
        channels: vec!["48club".into()],
        method: SendMethod::Bundle,
        outcome: TxOutcome::Pending,
        block: None,
        gas_used: None,
        gas_bnb: None,
        tip_bnb: None,
        cancel_hash: None,
        cancel_gas_bnb: None,
        approve_gas_bnb: None,
        tip_hash: None,
        tip_gas_bnb: None,
    };
    let e = GatewayError::new(ErrorCode::OutcomeUnknown, None, "исход неизвестен")
        .with_tx(chain.clone())
        .pending(swap_ctx::seed(&chain, None));
    SwapCtx::swap(WALLET, (COIN, USDT), (18, 18), &[], None, None).attach(e)
}

/// Ошибка «исход неизвестен» биржи: свой ID ордера.
pub fn cex_unknown() -> GatewayError {
    let p = PendingRef::order("JCT-USDT", "s587", rust_decimal::Decimal::new(219433, 1), &arb::core::types::Cash::Base);
    GatewayError::new(ErrorCode::OutcomeUnknown, None, "нет ответа биржи").pending(p)
}

/// Итог обмена по записанной квитанции; ok = нет — статус 0 (откат).
pub async fn dex(req: TradeRequest, ok: bool) -> GatewayResult<Option<TradeResult>> {
    let (hash, mut r) = receipt();
    if !ok {
        r.status = U64::from(0u8);
    }
    let sc = SwapCtx::of(dex_unknown().pending.as_deref().unwrap()).unwrap();
    rebuild(&ctx().await, req, &sc, hash, r).map(Some)
}

/// Итог ордера биржи; filled = нет — снят без исполнения.
pub fn cex(req: TradeRequest, filled: bool) -> GatewayResult<Option<TradeResult>> {
    let mut s = json!({
        "instType": "SPOT", "instId": "JCT-USDT", "ordId": "680800019749904384", "clOrdId": "s587", "px": "0.0062",
        "sz": "21943.3", "ordType": "ioc", "side": "sell", "tdMode": "cash", "accFillSz": "21943.3",
        "fillPx": "0.006248", "fillSz": "21943.3", "avgPx": "0.006248", "state": "filled",
        "fee": "-0.1371", "feeCcy": "USDT", "cTime": "1708587373361", "uTime": "1708587373362"
    });
    if !filled {
        for (k, v) in [("state", "canceled"), ("accFillSz", "0"), ("avgPx", ""), ("fee", "0"), ("feeCcy", "")] {
            s[k] = json!(v);
        }
    }
    let f = parse(&s).unwrap();
    Ok(Some(TradeResult {
        request: req,
        status: f.status(),
        filled_qty: f.filled,
        avg_price: f.avg,
        fees: Fee::single(f.fee, f.fee_asset),
        venue_ref: s["ordId"].as_str().unwrap().into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    }))
}

/// Окружение адаптера DEX для текстов ошибок: настоящая SQLite во временной папке, сети нет.
async fn ctx() -> Ctx {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("arb-orders-587-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let journal = Journal::new(db.clone(), broadcast::channel(64).0);
    let settings = Store::load(db, broadcast::channel(64).0, journal.clone()).await.unwrap();
    let gas = arb::settings::scope::Scope::Venue("bsc_dex".into());
    settings.set("dex.gas_ticker", gas, Some(json!("BNB")), "тест").await.unwrap();
    Ctx {
        raw: RawLog::start(d.join("raw"), settings.clone()),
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
        settings,
        vault: Vault::locked(d.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    }
}
