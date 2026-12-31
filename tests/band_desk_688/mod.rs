//! Файл: tests/band_desk_688/mod.rs
//! Что делает: площадка bingx стенда DEOD (tests/deod_661_common), которая ставит продажу через venues/band_sell.rs, как настоящие
//! адаптеры: отказ — записанный текст BingX (число предела в тексте) или, в режиме phemex, код 11055 на каждый ордер
//! (составлено по документации, числа нет). Шаг цены 0,000001, шаг количества 0,01, минимум 1 USDT — составлены тестом.
//! Кто вызывает: tests/band_core_688.rs, tests/band_stack_688.rs.
//! От чего зависит: arb::venues::{band_sell,band_price}, tests/deod_661_common.
#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use arb::settings::store::Store;
use arb::storage::journal::Journal;
use arb::venues::band_price::{Pair, tick_up};
use arb::venues::{band_sell, bingx, bybit, phemex};
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::deod_661_common::shop::Shop;
use crate::deod_661_common::{Stand, d};

pub struct Desk {
    shop: Shop,
    settings: Store,
    journal: Journal,
    kind: Kind,
}

/// Как площадка отвечает на продажу.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Отказы — записанный текст BingX.
    Bingx,
    /// Каждая продажа — отказ 11055.
    Phemex,
    /// Ордер снят с нулём — запись Bybit Cancelled, EC_ReachRiskPriceLimit (составлено по документации).
    Bybit,
}

/// Стенд, где bingx ставит продажу через обёртку решения 688.
pub async fn desk(s: Stand, phemex: bool) -> Stand {
    put(s, if phemex { Kind::Phemex } else { Kind::Bingx }).await
}

/// Стенд, где нулевой IOC bingx отвечает как снятый риск-пределом ордер Bybit.
pub async fn risk_desk(s: Stand) -> Stand {
    put(s, Kind::Bybit).await
}

async fn put(s: Stand, kind: Kind) -> Stand {
    let i = &s.core.inner.deps;
    let desk = Desk { shop: s.bingx.clone(), settings: i.settings.clone(), journal: i.journal.clone(), kind };
    i.gw.register(Arc::new(desk)).await;
    s
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Desk {
    async fn order(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        if self.kind == Kind::Phemex && req.side == Side::Sell {
            self.shop.0.orders.lock().unwrap().push((req, false));
            let raw = r#"{"code":11055,"msg":"TE_PRICE_TOO_SMALL"}"#;
            return Err(phemex::errors::from_code(200, "11055", "TE_PRICE_TOO_SMALL", phemex::errors::Op::Trade, raw));
        }
        let r = self.shop.order(req, false)?;
        if self.kind == Kind::Bybit && r.filled_qty.is_zero() {
            let state = serde_json::json!({"orderStatus": "Cancelled", "rejectReason": bybit::trade::RISK_LIMIT, "cumExecQty": "0"});
            return Err(bybit::trade::risk_cut("9", &state).unwrap());
        }
        Ok(r)
    }
}

#[async_trait::async_trait]
impl Venue for Desk {
    fn id(&self) -> VenueId { self.shop.id() }
    fn kind(&self) -> VenueKind { self.shop.kind() }
    async fn quote(&self, a: &arb::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> { self.shop.quote(a, side, qty).await }
    async fn quote_snapshot(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> { self.shop.quote_snapshot(a, side).await }
    async fn quote_rest(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> { self.shop.quote_rest(a, side).await }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        let band = band_sell::Band {
            settings: &self.settings,
            journal: &self.journal,
            venue: "bingx",
            post: "POST /openApi/spot/v1/trade/order",
            low: match self.kind {
                Kind::Bingx => bingx::errors::low,
                Kind::Phemex => phemex::errors::low,
                Kind::Bybit => bybit::errors::low,
            },
            spent: &AtomicU64::new(0),
        };
        let pair = |_: &arb::core::types::Pair| {
            let ok = |q: Decimal, p: Decimal| q * p >= Decimal::ONE;
            Some(Pair { ioc: true, up: tick_up(d("0.000001")), step: d("0.01"), ok: Box::new(ok) })
        };
        // Стакан — тот же, что у площадки; счёт котировок стенда не трогаем.
        let bids = |a: arb::core::types::Pair| async move { Some(self.shop.frozen(&a, Side::Sell).book.bids) };
        band_sell::trade(band, req, pair, band_sell::no_limit, bids, |r| self.order(r)).await
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> { self.shop.order(req, true) }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> { self.shop.balances().await }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> { self.shop.withdraw(req).await }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> { unused() }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}
