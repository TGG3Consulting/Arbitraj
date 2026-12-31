//! Файл: tests/return_dex_681_common/road.rs
//! Что делает: проверка механизма, не запись — площадка стенда tests/deod_661_common с переводом между кошельком DEX и
//! биржей: вывод, зачисление, баланс с locked, стоимость вывода. Ответы составлены по контракту шлюза.
//! Кто вызывает: tests/return_dex_681_common/mod.rs. От чего зависит: arb::gateway, tests/deod_661_common.

use std::sync::{Arc, Mutex};

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::deod_661_common::asset;
use crate::deod_661_common::shop::{Bids, Shop};

const HASH: &str = "0x00000000000000000000000000000000000000000000000000000000000006a1";

/// Что происходит между кошельком DEX и биржей.
#[derive(Default)]
pub struct Way {
    /// locked на счёте биржи.
    pub locked: Mutex<Decimal>,
    /// Счёт биржи станет чистым, как только бот прочитает кошелёк DEX (это делает повторный выбор).
    pub clears: Mutex<bool>,
    /// Количества запрошенных выводов.
    pub sent: Mutex<Vec<Decimal>>,
    /// Чтения счёта биржи: до первого чтения кошелька DEX, затем после каждого.
    pub reads: Mutex<Vec<usize>>,
    /// Кошелёк DEX не читается.
    pub mute: Mutex<bool>,
    /// Стаканы (биржа, DEX) после зачисления.
    pub after: Mutex<Option<(Bids, Bids)>>,
}

/// Площадка стенда с переводом.
#[derive(Clone)]
pub struct Road {
    pub shop: Shop,
    pub peer: Shop,
    pub way: Arc<Way>,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Road {
    fn dex(&self) -> bool {
        self.shop.kind() == VenueKind::Dex
    }

    fn moved(&self, asset: &Asset, amount: Decimal, status: TransferStatus) -> Transfer {
        Transfer {
            venue: self.id(),
            asset: asset.clone(),
            network: "BEP20".into(),
            amount,
            status,
            venue_ref: HASH.into(),
            tx_hash: Some(HASH.into()),
            fee: None,
            updated_at: chrono::Utc::now(),
        }
    }
}

#[async_trait::async_trait]
impl Venue for Road {
    fn id(&self) -> VenueId {
        self.shop.id()
    }
    fn kind(&self) -> VenueKind {
        self.shop.kind()
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, a: &arb::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.shop.quote(a, side, qty).await
    }
    async fn quote_snapshot(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.shop.quote_snapshot(a, side).await
    }
    async fn quote_rest(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.shop.quote_rest(a, side).await
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.shop.trade(req).await
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.shop.trade_market_sell(req).await
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        let mut all = self.shop.balances().await?;
        if self.dex() {
            self.way.reads.lock().unwrap().push(0);
            if *self.way.mute.lock().unwrap() {
                return Err(GatewayError::new(ErrorCode::Unreachable, Some(self.id()), "узел не отвечает"));
            }
            if *self.way.clears.lock().unwrap() {
                *self.way.locked.lock().unwrap() = Decimal::ZERO;
            }
        } else {
            *self.way.reads.lock().unwrap().last_mut().unwrap() += 1;
            all[0].locked = *self.way.locked.lock().unwrap();
        }
        Ok(all)
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        self.way.sent.lock().unwrap().push(req.amount);
        *self.shop.0.coin.lock().unwrap() -= req.amount;
        Ok(self.moved(&req.asset, req.amount, TransferStatus::Sent))
    }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> {
        let q = *self.way.sent.lock().unwrap().last().unwrap();
        Ok(self.moved(&asset(), q, TransferStatus::Sent))
    }
    /// Адрес есть только у биржи: перегон на DEX срывается до запроса вывода.
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        if self.dex() { unused() } else { Ok("стенд".into()) }
    }
    async fn deposit_status(&self, a: &Asset, _: &str) -> GatewayResult<Transfer> {
        let q = *self.way.sent.lock().unwrap().last().unwrap();
        *self.shop.0.coin.lock().unwrap() = q;
        if let Some((here, dex)) = self.way.after.lock().unwrap().take() {
            *self.shop.0.bids.lock().unwrap() = here;
            *self.peer.0.bids.lock().unwrap() = dex;
        }
        Ok(self.moved(a, q, TransferStatus::Credited))
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        Ok(vec![])
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}
