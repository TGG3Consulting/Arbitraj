//! Файл: tests/replay_587_common/mod.rs
//! Что делает: площадка, которая повторяет запись, — для тестов решений 587 и 588: ответ на вопрос об ордере (записанный
//! и разобранный рабочим кодом адаптера — orders.rs, или «нет ответа»), баланс монеты и денег, вывод и его зачисление по
//! записанному переводу. Чего в записи нет — BadResponse; считает вопросы и запоминает запросы вывода.
//! Кто вызывает: tests/core_sold_late_587.rs, core_sold_fixes_587.rs, core_sold_transfer_587.rs, core_partial_choose_588.rs.
//! От чего зависит: arb::gateway::contract, arb::core::types.
#![allow(dead_code)]

pub mod orders;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::pending::PendingRef;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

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

/// Записанный перевод: хеш и сколько пришло.
#[derive(Clone)]
pub struct Moved {
    pub hash: String,
    pub credited: Decimal,
}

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
    /// Решение 624: зачисление получателю пока не видно.
    pub hold: AtomicBool,
    /// Решение 624: площадка находит записанный вывод по номеру перевода (без своего ID).
    pub by_deal: bool,
    /// Решение 624: о чём спрашивали по номеру перевода.
    pub sought: Mutex<Vec<String>>,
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

    fn transfer(&self, asset: &Asset, amount: Decimal, status: TransferStatus) -> GatewayResult<Transfer> {
        let Some(m) = &self.tape.moved else {
            return self.none("перевод");
        };
        Ok(Transfer {
            venue: self.id.clone(),
            asset: asset.clone(),
            network: "BEP20".into(),
            amount,
            status,
            venue_ref: "w587".into(),
            tx_hash: (status != TransferStatus::Pending).then(|| m.hash.clone()),
            fee: None,
            updated_at: chrono::Utc::now(),
        })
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
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.none("все балансы")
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
        let t = self.transfer(&r.asset, r.amount, TransferStatus::Pending)?;
        *self.tape.cash.lock().unwrap() -= r.amount;
        self.tape.withdrawn.lock().unwrap().push(r);
        Ok(t)
    }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> {
        let last = self.tape.withdrawn.lock().unwrap().last().cloned();
        match last {
            Some(r) => self.transfer(&r.asset, r.amount, TransferStatus::Sent),
            None => self.none("вывод"),
        }
    }
    async fn resolve_withdraw(&self, r: WithdrawRequest, p: &PendingRef) -> GatewayResult<Option<Transfer>> {
        self.tape.sought.lock().unwrap().push(r.deal_id.clone());
        if !self.tape.by_deal || p.client_id.is_some() || p.sent_at_s.is_none() {
            let text = "площадка не умеет искать вывод";
            return Err(GatewayError::new(ErrorCode::NotApplicable, Some(self.id.clone()), text));
        }
        let t = self.transfer(&r.asset, r.amount, TransferStatus::Sent)?;
        self.tape.withdrawn.lock().unwrap().push(r);
        Ok(Some(t))
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        Ok("0x7f179f0808d7c43f750d154e026c07c069ae97ba".into())
    }
    async fn deposit_status(&self, a: &Asset, tx: &str) -> GatewayResult<Transfer> {
        if self.tape.hold.load(Ordering::SeqCst) {
            return Err(GatewayError::new(ErrorCode::DepositNotCredited, Some(self.id.clone()), "ещё не видно"));
        }
        match &self.tape.moved {
            Some(m) if m.hash == tx => self.transfer(a, m.credited, TransferStatus::Credited),
            _ => self.none("депозит"),
        }
    }
    async fn quote_fills(&self, _: &Asset, _: Side, qty: Decimal) -> GatewayResult<Decimal> {
        Ok(qty)
    }
    async fn quote(&self, _: &Asset, _: Side, _: Decimal) -> GatewayResult<Quote> {
        self.none("котировка")
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> {
        self.none("ордер")
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        self.none("проверка связи")
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        self.none("сети")
    }
    async fn subscribe_market(&self, _: Vec<Asset>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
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
