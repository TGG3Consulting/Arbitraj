//! Файл: tests/replay_587_common/mod.rs
//! Что делает: площадка, которая повторяет запись, — для тестов решений 587 и 588: ответ на вопрос об ордере (записанный
//! и разобранный рабочим кодом адаптера — orders.rs, или «нет ответа»), баланс монеты и денег, вывод и его зачисление по
//! записанному переводу, покупка монеты газа (shop.rs). Чего в записи нет — BadResponse; считает и запоминает запросы.
//! Кто вызывает: tests/core_sold_{late, fixes, transfer}_587.rs, core_partial_choose_588.rs. От чего зависит: arb::gateway, arb::core::types.
#![allow(dead_code, unused_imports)]

pub mod inner;
pub mod orders;
pub mod seek;
pub mod shop;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub use orders::Order;
pub use seek::{Moved, Seek};

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::pending::PendingRef;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

/// Что площадка отвечает и что у неё спросили.
#[derive(Default)]
pub struct Tape {
    pub orders: Mutex<VecDeque<Order>>,
    pub asked: AtomicUsize,
    /// Баланс монеты; None — баланс не прочитать.
    pub coin: Mutex<Option<Decimal>>,
    pub cash: Mutex<Decimal>,
    pub moved: Option<Moved>,
    pub withdrawn: Mutex<Vec<WithdrawRequest>>,
    /// Сколько раз просили вывести (и без ответа в записи).
    pub tried: AtomicUsize,
    /// Решение 624: что видно о выводе и приходе после перезапуска.
    pub seek: Seek,
    /// Что площадка отвечает о принятом выводе; покупка монеты газа (None — покупать нечего). Решения 613, 621.
    pub status: Mutex<shop::Status>,
    pub shop: Option<shop::Shop>, pub pending: Mutex<Option<(TradeRequest, PendingRef)>>,
    /// Счёт зачисления и торговый биржи (решение 633); None — счетов в записи нет.
    pub inner: Option<inner::Inner>,
}

#[derive(Clone)]
pub struct Replay {
    pub id: VenueId,
    pub kind: VenueKind,
    pub tape: Arc<Tape>,
}

impl Replay {
    pub fn new(id: &str, kind: VenueKind, tape: Tape) -> Self {
        Self { id: VenueId(id.into()), kind, tape: Arc::new(tape) }
    }

    pub fn asked(&self) -> usize {
        self.tape.asked.load(Ordering::SeqCst)
    }

    fn none<T>(&self, what: &str) -> GatewayResult<T> {
        let text = format!("в записи нет: {what}");
        Err(GatewayError::new(ErrorCode::BadResponse, Some(self.id.clone()), text))
    }
}

#[async_trait::async_trait]
impl Venue for Replay {
    fn id(&self) -> VenueId {
        self.id.clone()
    }
    fn kind(&self) -> VenueKind {
        self.kind
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn resolve_trade(&self, _: TradeRequest, _: &PendingRef) -> GatewayResult<Option<TradeResult>> {
        self.tape.asked.fetch_add(1, Ordering::SeqCst);
        let next = self.tape.orders.lock().unwrap().pop_front();
        match next {
            Some(Order::Says(r)) => *r,
            Some(Order::Silent) => std::future::pending().await,
            None => self.none("ордер"),
        }
    }
    async fn pending_for(&self, _: &str) -> GatewayResult<Option<(TradeRequest, PendingRef)>> { Ok(self.tape.pending.lock().unwrap().clone()) }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.none("все балансы")
    }
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        self.tape.inner.as_ref().map_or_else(|| self.none("счета"), |x| Ok(x.accounts(&self.id)))
    }
    fn account_role(&self, account: &str) -> AccountRole {
        inner::role(account)
    }
    async fn deposit_to_trading(&self, _: &Asset, amount: Decimal) -> GatewayResult<Option<String>> {
        self.tape.inner.as_ref().map_or(Ok(None), |x| x.shift(&self.id, amount))
    }
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        let free = if asset == "USDT" {
            *self.tape.cash.lock().unwrap()
        } else {
            let coin = *self.tape.coin.lock().unwrap();
            match coin {
                Some(q) => q,
                None => return self.none("баланс монеты"),
            }
        };
        let (venue, asset) = (self.id.clone(), asset.to_string());
        Ok(Some(Balance { venue, asset, free, locked: Decimal::ZERO }))
    }
    async fn withdraw(&self, r: WithdrawRequest) -> GatewayResult<Transfer> {
        self.tape.tried.fetch_add(1, Ordering::SeqCst);
        self.tape.status.lock().unwrap().accept(&self.id)?;
        let t = self.transfer(&r.asset, r.amount, TransferStatus::Pending)?;
        *self.tape.cash.lock().unwrap() -= r.amount;
        self.tape.withdrawn.lock().unwrap().push(r);
        Ok(t)
    }
    async fn withdrawal_status(&self, id: &str) -> GatewayResult<Transfer> {
        if let Some(t) = self.tape.seek.status(id) {
            return Ok(t);
        }
        // Отказ площадки — и после перезапуска, когда самого вывода в памяти стенда нет.
        let status = self.tape.status.lock().unwrap().reply(&self.id, id)?;
        let last = self.tape.withdrawn.lock().unwrap().last().cloned();
        match last {
            Some(r) => self.transfer(&r.asset, r.amount, status),
            None => self.none("вывод"),
        }
    }
    fn finds_withdrawal_by_transfer(&self) -> bool {
        !self.tape.seek.rows.is_empty()
    }
    async fn resolve_withdraw(&self, r: WithdrawRequest, p: &PendingRef) -> GatewayResult<Option<Transfer>> {
        self.tape.seek.withdrawal(&self.id, r, p)
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        Ok("0x7f179f0808d7c43f750d154e026c07c069ae97ba".into())
    }
    async fn deposit_status(&self, a: &Asset, tx: &str) -> GatewayResult<Transfer> {
        if let Some(seen) = self.tape.seek.credit(&self.id, a, tx).await {
            return seen;
        }
        match &self.tape.moved {
            Some(m) if m.hash == tx => self.transfer(a, m.credited, TransferStatus::Credited),
            _ => self.tape.status.lock().unwrap().deposit(&self.id).map_or_else(|| self.none("депозит"), Err),
        }
    }
    async fn quote_fills(&self, _: &arb::core::types::Pair, _: Side, qty: Decimal) -> GatewayResult<Decimal> {
        Ok(qty)
    }
    async fn quote(&self, _: &arb::core::types::Pair, _: Side, _: Decimal) -> GatewayResult<Quote> {
        self.none("котировка")
    }
    async fn trade(&self, r: TradeRequest) -> GatewayResult<TradeResult> {
        self.tape.asked.fetch_add(1, Ordering::SeqCst);
        self.tape.shop.as_ref().map_or_else(|| self.none("ордер"), |s| s.order(r))
    }
    async fn quote_snapshot(&self, _: &arb::core::types::Pair, _: Side) -> GatewayResult<arb::gateway::frozen::QuoteSnapshot> {
        self.tape.shop.as_ref().map_or_else(|| self.none("снимок"), |s| Ok(Arc::new(s.book.clone()) as _))
    }
    async fn wallet_address(&self) -> GatewayResult<String> {
        self.deposit_address(&Asset { chain: None, ticker: String::new(), contract: None }, "").await
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        self.none("проверка связи")
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        self.tape.shop.as_ref().map_or_else(|| self.none("сети"), |s| Ok(s.nets.clone()))
    }
    async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        self.none("поток")
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        self.none("стоимость вывода")
    }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> {
        self.none("проверка монет")
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        self.none("виды пулов")
    }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        self.none("каналы")
    }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> {
        self.none("канал")
    }
}
