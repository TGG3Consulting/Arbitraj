//! Файл: tests/exec_range_common/lane.rs
//! Что делает: проверка механизма, не запись — площадка стенда tests/deod_661_common, у которой тест включает снятие продажи с
//! нулём исполнения (с пометкой «диапазон исполнения» или без неё) и перевод: адрес, вывод, зачисление. Ответы составлены по
//! контракту шлюза. Ловушки теста срабатывают после события («order bingx», «quote poloniex», «address poloniex», «balance bingx»).
//! Кто вызывает: tests/exec_range_common/mod.rs. От чего зависит: way.rs, arb::gateway, tests/deod_661_common.

use std::sync::Arc;
use std::time::Duration;

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::deod_661_common::shop::Shop;
use crate::deod_661_common::{asset, d};

use super::way::{Cut, Way};

/// Комиссия вывода стенда (справочник сетей tests/deod_661_common): приходит на столько меньше.
const FEE: &str = "33";
/// Текст снятия — один и тот же с пометкой и без неё: различаться должна только пометка.
pub const CUT: &str = "составлено по документации: ордер снят, исполнено 0";

/// Площадка стенда со снятием продаж и переводом.
#[derive(Clone)]
pub struct Lane {
    pub shop: Shop,
    pub way: Arc<Way>,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

/// Факт обмена, откатившегося в блоке.
fn reverted() -> ChainTx {
    ChainTx {
        hash: alloy_primitives::B256::repeat_byte(7),
        nonce: 1,
        channels: vec![],
        method: SendMethod::Single,
        outcome: TxOutcome::Reverted,
        block: Some(1),
        gas_used: Some(1),
        gas_bnb: None,
        tip_bnb: None,
        cancel_hash: None,
        cancel_gas_bnb: None,
        approve_gas_bnb: None,
        tip_hash: None,
        tip_gas_bnb: None,
    }
}

impl Lane {
    fn order(&self, req: TradeRequest, market: bool) -> GatewayResult<TradeResult> {
        let cut = self.way.cuts.lock().unwrap().get(self.shop.0.id).copied();
        // Ответ, заданный тестом поимённо (отказ по цене), — раньше общего снятия.
        let scripted = !self.shop.0.replies.lock().unwrap().is_empty();
        let out = match cut.filter(|_| !scripted) {
            None => self.shop.order(req, market),
            Some(kind) => {
                self.shop.0.orders.lock().unwrap().push((req, market));
                let zero = GatewayError::new(ErrorCode::OrderNotFilled, Some(self.id()), CUT);
                Err(match kind {
                    Cut::Range => zero.out_of_range(),
                    Cut::Plain => zero,
                    Cut::Reverted => GatewayError::new(ErrorCode::SwapReverted, Some(self.id()), "составлено: откат в блоке")
                        .with_tx(reverted())
                        .swap_reverted(),
                })
            }
        };
        self.way.fire("order", self.shop.0.id);
        out
    }

    /// Перевод номер `n` (с единицы): номер — в хеше.
    fn moved(&self, n: usize, amount: Decimal, status: TransferStatus) -> Transfer {
        let hash = format!("0x{n:064x}");
        Transfer {
            venue: self.id(),
            asset: asset(),
            network: "BEP20".into(),
            amount,
            status,
            venue_ref: hash.clone(),
            tx_hash: Some(hash),
            fee: None,
            updated_at: chrono::Utc::now(),
        }
    }

    /// Номер и сумма вывода по его хешу.
    fn found(&self, hash: &str) -> (usize, Decimal) {
        let n = usize::from_str_radix(hash.trim_start_matches("0x"), 16).unwrap();
        (n, self.way.sent.lock().unwrap()[n - 1].1)
    }
}

#[async_trait::async_trait]
impl Venue for Lane {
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
        let snap = self.shop.quote_snapshot(a, side).await;
        self.way.fire("quote", self.shop.0.id);
        snap
    }
    async fn quote_rest(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.shop.quote_rest(a, side).await
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.order(req, false)
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.order(req, true)
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        let all = self.shop.balances().await;
        self.way.fire("balance", self.shop.0.id);
        all
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        // Ответ биржи не мгновенный: снимок посторонних монет у получателя успевает прочитаться, как в работе.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut sent = self.way.sent.lock().unwrap();
        sent.push((self.shop.0.id, req.amount));
        self.way.what.lock().unwrap().push(req.asset.ticker.clone());
        if *self.way.refuse.lock().unwrap() {
            let t = "составлено по формату: вывод отклонён";
            return Err(GatewayError::new(ErrorCode::WithdrawRejected, Some(req.venue), t));
        }
        *self.shop.0.coin.lock().unwrap() -= req.amount;
        Ok(self.moved(sent.len(), req.amount, TransferStatus::Sent))
    }
    async fn withdrawal_status(&self, hash: &str) -> GatewayResult<Transfer> {
        let (n, q) = self.found(hash);
        Ok(self.moved(n, q, TransferStatus::Sent))
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        self.way.fire("address", self.shop.0.id);
        let mut left = self.way.no_address.lock().unwrap();
        if *left > 0 {
            *left -= 1;
            return unused();
        }
        Ok("стенд".into())
    }
    async fn deposit_status(&self, _: &Asset, hash: &str) -> GatewayResult<Transfer> {
        let (n, q) = self.found(hash);
        let got = q - d(FEE);
        let mut landed = self.way.landed.lock().unwrap();
        if !landed.contains(&n) {
            landed.push(n);
            *self.shop.0.coin.lock().unwrap() += got;
            if let Some((shop, bids)) = self.way.after.lock().unwrap().take() {
                *shop.0.bids.lock().unwrap() = bids;
            }
        }
        Ok(self.moved(n, got, TransferStatus::Credited))
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { Ok(vec![]) }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}
