//! Файл: tests/deod_661_common/venue.rs
//! Что делает: контракт шлюза для площадки стенда (shop.rs): котировки, ордера, баланс; вывод отклоняется; прочее в тестах
//! решения 661 не используется — NotApplicable.
//! Кто вызывает: ядро в тестах tests/sell_split_*_661.rs.
use std::sync::Arc;

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use super::{COIN, asset};
use super::shop::Shop;

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

#[async_trait::async_trait]
impl Venue for Shop {
    fn id(&self) -> VenueId {
        VenueId(self.0.id.into())
    }
    fn kind(&self) -> VenueKind {
        self.0.kind
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, a: &arb::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        Ok(self.frozen(a, side).price(qty))
    }
    async fn quote_snapshot(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        let snap = Arc::new(self.frozen(a, side));
        *self.0.quotes.lock().unwrap() += 1;
        if let Some(b) = self.0.after_quote.lock().unwrap().pop_front() {
            *self.0.bids.lock().unwrap() = b;
        }
        Ok(snap)
    }
    async fn quote_rest(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        Ok(Arc::new(self.frozen(a, side)))
    }
    fn deeper(&self, seen: usize, rest: bool) -> arb::gateway::deep_book::Deeper {
        self.0.deep.deeper(seen, rest)
    }
    async fn quote_deep(&self, a: &arb::core::types::Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        super::deep::quote(self, a, side, rows).await
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.order(req, false)
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.order(req, true)
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        Ok(vec![Balance {
            venue: self.id(),
            // Как у ядра (venue_ticker::balance_key): у биржи — тикер, у DEX — адрес монеты.
            asset: match self.0.kind {
                VenueKind::Cex => COIN.into(),
                VenueKind::Dex => format!("{:#x}", asset().contract.unwrap()),
            },
            free: *self.0.coin.lock().unwrap(),
            locked: Decimal::ZERO,
        }])
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        *self.0.withdrawals.lock().unwrap() += 1;
        let t = "составлено по формату: вывод отклонён";
        Err(GatewayError::new(ErrorCode::WithdrawRejected, Some(req.venue), t))
    }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> {
        unused()
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        unused()
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        unused()
    }
    async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        unused()
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        unused()
    }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> {
        unused()
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        unused()
    }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> {
        unused()
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        unused()
    }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        unused()
    }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> {
        unused()
    }
}
