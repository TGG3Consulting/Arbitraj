//! Файл: tests/multicur_guard_common/buyer.rs
//! Что делает: проверка механизма, не запись — биржа стенда tests/exec_range_common, на которой можно ещё и купить: продавцы,
//! свободный USDT, сети монеты, коридор цены, «стакан потока устарел». Подписки записываются. Ответы составлены по контракту шлюза.
//! Кто вызывает: tests/multicur_guard_770.rs. От чего зависит: tests/exec_range_common/lane.rs, arb::gateway.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::{BookFee, FrozenBook, QuoteSnapshot};
use arb::gateway::price_band::PriceBand;
use rust_decimal::Decimal;
use tokio::sync::{mpsc, oneshot};

use crate::deod_661_common::shop::Bids;
use crate::deod_661_common::d;
use crate::exec_range_common::lane::Lane;

use super::shim::{On, coin, mark};

pub type Asked = Arc<Mutex<Vec<(String, Side, Decimal)>>>;

#[derive(Default)]
pub struct Till {
    pub asks: Mutex<Bids>,
    pub usdt: Mutex<Decimal>,
    /// Решение 770: свободно USDC; 0 — строки в ответе биржи нет.
    pub usdc: Mutex<Decimal>,
    pub nets: Mutex<Vec<CoinNetworkInfo>>,
    pub hold: Mutex<Option<WithdrawHold>>,
    /// Решение 770: запросы денег по порядку — «балансы» и «удержания <валюта>».
    pub money_asked: Mutex<Vec<String>>,
    pub band: Mutex<Option<PriceBand>>,
    /// Стакан потока устарел: снимок — только по REST.
    pub stale: AtomicBool,
    pub rest: AtomicUsize,
    pub buys: Mutex<Vec<TradeRequest>>,
    /// Покупка пришла (первый конец) и ждёт разрешения (второй): что в учёте до ордера.
    pub gate: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    pub subs: Mutex<Vec<Vec<String>>>,
    /// Котировки по порядку, общие у всех площадок стенда: площадка, сторона, объём.
    pub asked: Asked,
    /// DEX: маршрут и затраты каждой котировки.
    pub plan: Mutex<Option<(DexRoute, Vec<Cost>)>>,
    /// DEX: квитанция и комиссии каждой продажи.
    pub mined: Mutex<Option<(ChainTx, Vec<Fee>)>>,
}

#[derive(Clone)]
pub struct Buyer {
    pub lane: Lane,
    pub till: Arc<Till>,
}

/// Число запроса — одинаково для числа и для цены с типом.
fn num(x: impl std::fmt::Display) -> Decimal {
    d(&x.to_string())
}

impl Buyer {
    fn asks(&self, a: &Asset) -> FrozenBook {
        let mut x = self.lane.shop.full(a, Side::Buy);
        x.book.asks = self.till.asks.lock().unwrap().clone();
        x.fee = BookFee { rate: Decimal::new(1, 3), per_coin: false, asset: "USDT".into(), paid_in: None };
        x
    }

    fn frozen(&self, on: &On, side: Side) -> FrozenBook {
        let a = coin(on);
        mark(on, if side == Side::Buy { self.asks(a) } else { self.lane.shop.frozen(a, side) })
    }

    fn bought(&self, req: TradeRequest) -> TradeResult {
        let (mut got, mut sum) = (Decimal::ZERO, Decimal::ZERO);
        for l in self.till.asks.lock().unwrap().iter() {
            if got >= req.qty || l.price > num(req.worst_price) {
                break;
            }
            let take = l.qty.min(req.qty - got);
            got += take;
            sum += take * l.price;
        }
        *self.lane.shop.0.coin.lock().unwrap() += got;
        *self.till.usdt.lock().unwrap() -= sum;
        self.till.buys.lock().unwrap().push(req.clone());
        let status = match (got.is_zero(), got >= req.qty) {
            (true, _) => TradeStatus::NotFilled,
            (_, true) => TradeStatus::Filled,
            _ => TradeStatus::PartiallyFilled,
        };
        TradeResult {
            status,
            filled_qty: got,
            avg_price: if got.is_zero() { got } else { sum / got },
            fees: vec![Fee { asset: "USDT".into(), amount: sum * Decimal::new(1, 3), usd: None, protocol: false }],
            venue_ref: "стенд-покупка".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
            request: req,
        }
    }
}

#[async_trait::async_trait]
impl Venue for Buyer {
    fn id(&self) -> VenueId {
        self.lane.id()
    }
    fn kind(&self) -> VenueKind {
        self.lane.kind()
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, a: &On, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.till.asked.lock().unwrap().push((self.id().0, side, qty));
        let mut q = self.frozen(a, side).price(qty);
        if let Some((route, costs)) = self.till.plan.lock().unwrap().clone() {
            q.route = Some(route);
            q.costs.extend(costs);
        }
        Ok(q)
    }
    async fn quote_snapshot(&self, a: &On, side: Side) -> GatewayResult<QuoteSnapshot> {
        if self.till.stale.load(Ordering::SeqCst) {
            return Err(GatewayError::new(ErrorCode::StaleData, Some(self.id()), "составлено: стакан устарел"));
        }
        Ok(Arc::new(self.frozen(a, side)))
    }
    async fn quote_rest(&self, a: &On, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.till.rest.fetch_add(1, Ordering::SeqCst);
        // Ответ не мгновенный: параллельный вызов успевает встать в ожидание.
        tokio::time::sleep(Duration::from_millis(100)).await;
        Ok(Arc::new(self.frozen(a, side)))
    }
    async fn price_band(&self, _: &On) -> GatewayResult<Option<PriceBand>> {
        Ok(self.till.band.lock().unwrap().clone())
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        if req.side == Side::Sell {
            let mut r = self.lane.trade(req).await?;
            if let Some((tx, fees)) = self.till.mined.lock().unwrap().clone() {
                r.chain = Some(tx);
                r.fees = fees;
            }
            return Ok(r);
        }
        let gate = self.till.gate.lock().unwrap().take();
        if let Some((came, go)) = gate {
            let _ = came.send(());
            let _ = go.await;
        }
        Ok(self.bought(req))
    }
    async fn check_order(&self, _: &TradeRequest) -> GatewayResult<()> {
        Ok(())
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.lane.trade_market_sell(req).await
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        let row = |asset: &str, free: Decimal| Balance { venue: self.id(), asset: asset.into(), free, locked: Decimal::ZERO };
        self.till.money_asked.lock().unwrap().push("балансы".into());
        let mut all = self.lane.balances().await?;
        all.push(row("USDT", *self.till.usdt.lock().unwrap()));
        all.push(row("BNB", Decimal::ONE));
        let usdc = *self.till.usdc.lock().unwrap();
        if !usdc.is_zero() {
            all.push(row("USDC", usdc));
        }
        Ok(all)
    }
    async fn withdraw_hold(&self, cur: &str) -> GatewayResult<WithdrawHold> {
        self.till.money_asked.lock().unwrap().push(format!("удержания {cur}"));
        Ok(self.till.hold.lock().unwrap().clone().unwrap_or_else(|| WithdrawHold::of(vec![])))
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        self.lane.withdraw(req).await
    }
    async fn withdrawal_status(&self, id: &str) -> GatewayResult<Transfer> {
        self.lane.withdrawal_status(id).await
    }
    async fn deposit_address(&self, a: &Asset, net: &str) -> GatewayResult<String> {
        self.lane.deposit_address(a, net).await
    }
    async fn deposit_status(&self, a: &Asset, hash: &str) -> GatewayResult<Transfer> {
        self.lane.deposit_status(a, hash).await
    }
    async fn withdraw_cost(&self, a: &Asset, net: &str, qty: Decimal) -> GatewayResult<Vec<Cost>> {
        self.lane.withdraw_cost(a, net, qty).await
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        let now = chrono::Utc::now();
        Ok(self.till.nets.lock().unwrap().iter().cloned().map(|mut n| {
            n.updated_at = now;
            n
        }).collect())
    }
    async fn subscribe_market(&self, a: Vec<On>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        self.till.subs.lock().unwrap().push(a.iter().map(|x| coin(x).ticker.clone()).collect());
        Ok(())
    }
    async fn settlement_profile(&self, _: alloy_primitives::Address) -> GatewayResult<(u64, u8, Option<Decimal>)> {
        Ok((1, 18, None))
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        self.lane.check_connection().await
    }
    async fn recheck_coins(&self, a: Vec<Asset>) -> GatewayResult<()> {
        self.lane.recheck_coins(a).await
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        self.lane.dex_families().await
    }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        self.lane.send_channels().await
    }
    async fn check_send_channel(&self, x: &str) -> GatewayResult<ConnectionCheck> {
        self.lane.check_send_channel(x).await
    }
}
