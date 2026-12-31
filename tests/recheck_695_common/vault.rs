//! Файл: tests/recheck_695_common/vault.rs
//! Что делает: проверка механизма, не запись — площадка стенда tests/withdraw_closed_common/door.rs, у которой есть второй счёт (Funding),
//! замороженные остатки и перевод Funding → Spot. Составлено по контракту шлюза (tradable_account_balances, account_role, move_to_trading).
//! Чтение и перевод можно остановить посередине (Gate), отказ вывода — дополнить тем, куда легли монеты.
//! Кто вызывает: tests/recheck_695_common/mod.rs. От чего зависит: arb::gateway, tests/withdraw_closed_common/door.rs.

use std::sync::{Arc, Mutex};

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use rust_decimal::Decimal;
use tokio::sync::{Notify, mpsc};

use crate::deod_661_common::COIN;
use crate::withdraw_closed_common::door::Door;

pub const SPOT: &str = "Спот";
pub const FUND: &str = "Фонд (Funding)";

/// Остановка посередине запроса: `inside` — запрос дошёл, `go` — отпустить.
#[derive(Default)]
pub struct Gate {
    pub inside: Notify,
    pub go: Notify,
}

pub type Hook = Box<dyn FnOnce() + Send>;

/// Счета биржи. Свободное на Spot — монеты площадки стенда (Shop.coin).
#[derive(Default)]
pub struct Shelf {
    pub spot_locked: Mutex<Decimal>,
    pub funding: Mutex<Decimal>,
    pub funding_locked: Mutex<Decimal>,
    /// Сколько пар Spot + Funding прочитано.
    pub reads: Mutex<usize>,
    /// Запрошенные переводы Funding → Spot.
    pub moves: Mutex<Vec<Decimal>>,
    /// Следующий перевод биржа отклонит.
    pub deny_move: Mutex<bool>,
    pub hold_read: Mutex<Option<Arc<Gate>>>,
    pub hold_move: Mutex<Option<Arc<Gate>>>,
    /// Каким ключом биржа подписывает запросы; None — не проверяется (как rest.rs адаптера, gateway/cash_signer.rs verify).
    pub key: Mutex<Option<String>>,
    /// Что станет со счетами при следующем отказе вывода.
    pub on_refusal: Mutex<Option<Hook>>,
}

/// Ждёт, если остановка заказана.
async fn hold(slot: &Mutex<Option<Arc<Gate>>>) {
    let gate = slot.lock().unwrap().take();
    if let Some(g) = gate {
        g.inside.notify_one();
        g.go.notified().await;
    }
}

#[derive(Clone)]
pub struct Vault {
    pub door: Door,
    pub shelf: Arc<Shelf>,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Vault {
    fn signed(&self) -> GatewayResult<()> {
        let key = self.shelf.key.lock().unwrap().clone();
        key.map_or(Ok(()), |k| arb::gateway::cash_signer::verify(&k))
    }

    fn account(&self, name: &str, free: Decimal, locked: Decimal) -> AccountBalances {
        let row = Balance { venue: self.id(), asset: COIN.into(), free, locked };
        AccountBalances { account: name.into(), balances: vec![row], error: None, note: None }
    }
}

#[async_trait::async_trait]
impl Venue for Vault {
    fn id(&self) -> VenueId {
        self.door.id()
    }
    fn kind(&self) -> VenueKind {
        self.door.kind()
    }
    fn withdraw_closed(&self) -> Option<WithdrawClosed> {
        self.door.withdraw_closed()
    }
    fn account_role(&self, account: &str) -> AccountRole {
        match account {
            SPOT => AccountRole::Trading,
            FUND => AccountRole::ToTrading,
            _ => AccountRole::Other,
        }
    }
    async fn tradable_account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        self.signed()?;
        *self.shelf.reads.lock().unwrap() += 1;
        let spot = self.account(SPOT, *self.door.lane.shop.0.coin.lock().unwrap(), *self.shelf.spot_locked.lock().unwrap());
        let fund = self.account(FUND, *self.shelf.funding.lock().unwrap(), *self.shelf.funding_locked.lock().unwrap());
        hold(&self.shelf.hold_read).await;
        Ok(vec![spot, fund])
    }
    async fn move_to_trading(&self, _: &Asset, amount: Decimal) -> GatewayResult<String> {
        self.signed()?;
        self.shelf.moves.lock().unwrap().push(amount);
        hold(&self.shelf.hold_move).await;
        if std::mem::take(&mut *self.shelf.deny_move.lock().unwrap()) {
            return Err(GatewayError::new(ErrorCode::OrderRejected, Some(self.id()), "составлено по контракту: перевод отклонён"));
        }
        *self.shelf.funding.lock().unwrap() -= amount;
        *self.door.lane.shop.0.coin.lock().unwrap() += amount;
        Ok("перевод принят".into())
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        let r = self.door.withdraw(req).await;
        let hook = if r.is_err() { self.shelf.on_refusal.lock().unwrap().take() } else { None };
        if let Some(f) = hook {
            f();
        }
        r
    }
    async fn quote(&self, a: &arb::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.door.quote(a, side, qty).await
    }
    async fn quote_snapshot(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.door.quote_snapshot(a, side).await
    }
    async fn quote_rest(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.door.quote_rest(a, side).await
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.signed()?;
        self.door.trade(req).await
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.signed()?;
        self.door.trade_market_sell(req).await
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.signed()?;
        self.door.balances().await
    }
    async fn withdrawal_status(&self, hash: &str) -> GatewayResult<Transfer> {
        self.door.withdrawal_status(hash).await
    }
    async fn deposit_address(&self, a: &Asset, net: &str) -> GatewayResult<String> {
        self.door.deposit_address(a, net).await
    }
    async fn deposit_status(&self, a: &Asset, hash: &str) -> GatewayResult<Transfer> {
        self.door.deposit_status(a, hash).await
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
