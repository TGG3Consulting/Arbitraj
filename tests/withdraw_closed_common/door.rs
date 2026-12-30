//! Файл: tests/withdraw_closed_common/door.rs
//! Что делает: проверка механизма, не запись — площадка стенда tests/exec_range_common/lane.rs, у которой вывод закрывается до срока: во
//! время срока запрос не уходит (как пауза адаптера, rate_pause.rs gate), ответы на дошедшие запросы задаёт тест. Составлено по контракту.
//! Кто вызывает: tests/withdraw_closed_common/mod.rs. От чего зависит: arb::gateway, tests/exec_range_common/lane.rs.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::exec_range_common::lane::Lane;

/// Шаг ждущих выводов стенда.
pub const GAP: Duration = Duration::from_secs(1);

/// Ответ на запрос вывода, дошедший до биржи; ответов не осталось — вывод принят.
#[derive(Clone, Copy)]
pub enum Out {
    /// Слишком часто: вывод закрыт на срок (None — срока в ответе нет).
    Limit(Option<Duration>),
    Refuse(ErrorCode),
}

/// Что с выводом.
#[derive(Default)]
pub struct Lock {
    until: Mutex<Option<Instant>>,
    pub answers: Mutex<VecDeque<Out>>,
    /// Когда запросы дошли до биржи.
    pub asked: Mutex<Vec<Instant>>,
}

impl Lock {
    /// Закрывает вывод с этого мига. Возвращает: конец.
    pub fn shut(&self, long: Duration) -> Instant {
        let end = Instant::now() + long;
        *self.until.lock().unwrap() = Some(end);
        end
    }

    pub fn open(&self) {
        *self.until.lock().unwrap() = None;
    }

    pub fn plan(&self, list: &[Out]) {
        self.answers.lock().unwrap().extend(list.iter().copied());
    }

    fn left(&self) -> Option<Duration> {
        let left = self.until.lock().unwrap().as_ref()?.saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some(left)
    }
}

#[derive(Clone)]
pub struct Door {
    pub lane: Lane,
    pub lock: Arc<Lock>,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

#[async_trait::async_trait]
impl Venue for Door {
    fn id(&self) -> VenueId {
        self.lane.id()
    }
    fn kind(&self) -> VenueKind {
        self.lane.kind()
    }
    fn withdraw_closed(&self) -> Option<WithdrawClosed> {
        self.lock.left().map(|left| WithdrawClosed { left, gap: GAP })
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        let often = || GatewayError::new(ErrorCode::RateLimited, Some(self.id()), "составлено по контракту: слишком часто");
        if self.lock.left().is_some() {
            return Err(often());
        }
        self.lock.asked.lock().unwrap().push(Instant::now());
        let answer = self.lock.answers.lock().unwrap().pop_front();
        match answer {
            Some(Out::Limit(long)) => {
                if let Some(long) = long {
                    self.lock.shut(long);
                }
                Err(often())
            }
            Some(Out::Refuse(code)) => Err(GatewayError::new(code, Some(self.id()), "составлено по контракту: отказ вывода")),
            None => self.lane.withdraw(req).await,
        }
    }
    async fn quote(&self, a: &arb::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.lane.quote(a, side, qty).await
    }
    async fn quote_snapshot(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.lane.quote_snapshot(a, side).await
    }
    async fn quote_rest(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.lane.quote_rest(a, side).await
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.lane.trade(req).await
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.lane.trade_market_sell(req).await
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.lane.balances().await
    }
    async fn withdrawal_status(&self, hash: &str) -> GatewayResult<Transfer> {
        self.lane.withdrawal_status(hash).await
    }
    async fn deposit_address(&self, a: &Asset, net: &str) -> GatewayResult<String> {
        self.lane.deposit_address(a, net).await
    }
    async fn deposit_status(&self, a: &Asset, hash: &str) -> GatewayResult<Transfer> {
        self.lane.deposit_status(a, hash).await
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
