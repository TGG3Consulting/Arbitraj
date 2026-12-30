//! Файл: tests/return_depth_682_common/pool.rs
//! Что делает: проверка механизма, не запись — синтетическая площадка DEX решения 682: цена — по уровням, заданным тестом, вне
//! цены — газ и (если задана) доля от выручки. Помнит, какие количества у неё спросили; перед ответом исполняет ловушку теста
//! (появился сосед, сдвинулась цена); одно количество умеет отвергнуть. Адреса для вывода нет: перегон срывается до запроса.
//! Кто вызывает: tests/return_depth_*_682.rs. От чего зависит: arb::gateway, tests/deod_661_common/shop.rs.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::deod_661_common::Stand;
use crate::deod_661_common::shop::Shop;

pub type Hook = Box<dyn FnOnce() + Send>;

/// Площадка: уровни — у `shop` (их меняет тест).
#[derive(Clone)]
pub struct Pool {
    pub shop: Shop,
    pub gas: Decimal,
    /// Доля выручки вне цены.
    pub pct: Decimal,
    pub local: bool,
    pub asked: Arc<Mutex<Vec<Decimal>>>,
    /// Перед ответом на очередную котировку.
    pub hooks: Arc<Mutex<VecDeque<Hook>>>,
    /// Котировка на это количество не отвечает.
    pub refuse: Arc<Mutex<Option<Decimal>>>,
}

/// Ставит площадку на место bsc_dex стенда.
pub async fn install(s: &Stand, gas: Decimal, pct: Decimal, local: bool) -> Pool {
    let p = Pool {
        shop: s.dex.clone(),
        gas,
        pct,
        local,
        asked: Default::default(),
        hooks: Default::default(),
        refuse: Default::default(),
    };
    s.core.inner.deps.gw.register(Arc::new(p.clone())).await;
    p
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

#[async_trait::async_trait]
impl Venue for Pool {
    fn id(&self) -> VenueId {
        self.shop.id()
    }
    fn kind(&self) -> VenueKind {
        self.shop.kind()
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    fn quote_local(&self, _: &arb::core::types::Pair, _: Side) -> bool {
        self.local
    }
    async fn quote(&self, a: &arb::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.asked.lock().unwrap().push(qty);
        let hook = self.hooks.lock().unwrap().pop_front();
        if let Some(f) = hook {
            f();
        }
        if *self.refuse.lock().unwrap() == Some(qty) {
            return Err(GatewayError::new(ErrorCode::Unreachable, Some(self.id()), "составлено тестом"));
        }
        let mut q = self.shop.frozen(a, side).price(qty);
        let usd = q.avg_price * q.fillable_qty;
        q.costs = vec![
            Cost::new(CostKind::Gas, self.gas, "USDT", false),
            Cost::new(CostKind::TradeFee, usd * self.pct, "USDT", false),
        ];
        Ok(q)
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.shop.balances().await
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.shop.trade(req).await
    }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> { unused() }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> { unused() }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}
