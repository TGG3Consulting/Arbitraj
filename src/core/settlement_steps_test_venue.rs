//! Файл: core/settlement_steps_test_venue.rs
//! Что делает: синтетическая биржа-отправитель вывода для settlement_steps_tests.rs (того же вида, что
//! settlement_to_trading_test_venue.rs и cash_order_test_venue.rs). Ведёт себя как адаптер биржи по контракту шлюза:
//! свой ID попытки (как requestId Bybit, withdrawOrderId MEXC) пишется до POST через settlement_intent::before_send,
//! затем ответ сценария — принят, однозначный отказ (WithdrawRejected), удержание (WithdrawLocked, решение 253),
//! исход неизвестен (OutcomeUnknown с «чем найти»). Статус вывода и поиск по своему ID — тоже по сценарию (в том числе
//! найден с окончательным отказом).
//! Кто вызывает: settlement_steps_tests.rs (модуль venue), transfer_chain_hash_tests.rs (через него).
//! От чего зависит: gateway/contract.rs (Venue), gateway/settlement_intent.rs, core/types.
use crate::{
    core::types::*,
    gateway::{contract::*, errors::*, events::MarketEvent, pending::PendingRef},
};
use rust_decimal::Decimal;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::mpsc;

/// Ответ площадки на POST вывода.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Post {
    Accepted,
    Refused,
    Locked,
    Unknown,
}

/// Ответ статуса вывода и поиска по своему ID.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Later {
    /// Отправлен, хеш есть.
    Sent,
    /// Отклонён площадкой после принятия (деньги вернулись).
    Rejected,
    /// Поиск по своему ID: не найден.
    NotFound,
    /// Поиск по своему ID: найден с окончательным отказом (WithdrawRejected без «чем найти»: XT FAIL/CANCEL, Gate
    /// CANCEL/REJECT, Binance status 3).
    FoundRejected,
}

pub(crate) struct Sender {
    pub venue: VenueId,
    pub post: Mutex<Post>,
    pub later: Mutex<Later>,
    /// Вызовы POST (вывод) — двойной вывод виден по счётчику.
    pub posts: AtomicUsize,
}

impl Sender {
    pub fn new(venue: &str, post: Post, later: Later) -> Self {
        Self {
            venue: VenueId(venue.into()),
            post: Mutex::new(post),
            later: Mutex::new(later),
            posts: 0.into(),
        }
    }

    fn transfer(&self, req: &WithdrawRequest, id: &str, status: TransferStatus) -> Transfer {
        Transfer {
            venue: self.venue.clone(),
            asset: req.asset.clone(),
            network: req.network.clone(),
            amount: req.amount,
            status,
            venue_ref: id.into(),
            tx_hash: (status == TransferStatus::Sent).then(|| "0xab".repeat(32)),
            fee: None,
            updated_at: chrono::Utc::now(),
        }
    }

    fn err(&self, code: ErrorCode, text: &str) -> GatewayError {
        GatewayError::new(code, Some(self.venue.clone()), text)
    }
}

#[async_trait::async_trait]
impl Venue for Sender {
    fn id(&self) -> VenueId {
        self.venue.clone()
    }
    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        let n = self.posts.fetch_add(1, Ordering::SeqCst) + 1;
        let id = format!("w{n}{}", req.deal_id);
        let lookup = PendingRef {
            sent_at_s: Some(0),
            ..PendingRef::withdraw(&id)
        };
        crate::gateway::settlement_intent::before_send(&lookup).await?;
        match *self.post.lock().unwrap() {
            Post::Accepted => Ok(self.transfer(&req, &format!("id-{id}"), TransferStatus::Pending)),
            Post::Refused => Err(self.err(ErrorCode::WithdrawRejected, "код 131002: адрес/сеть")),
            Post::Locked => Err(self.err(ErrorCode::WithdrawLocked, "вывод временно удержан")),
            Post::Unknown => Err(self
                .err(ErrorCode::OutcomeUnknown, "нет ответа")
                .pending(lookup)),
        }
    }
    async fn withdrawal_status(&self, id: &str) -> GatewayResult<Transfer> {
        let req = WithdrawRequest {
            venue: self.venue.clone(),
            asset: Asset {
                chain: None,
                ticker: "X".into(),
                contract: None,
            },
            network: String::new(),
            address: String::new(),
            amount: Decimal::ONE,
            deal_id: String::new(),
        };
        Ok(match *self.later.lock().unwrap() {
            Later::Rejected => self.transfer(&req, id, TransferStatus::Rejected),
            _ => self.transfer(&req, id, TransferStatus::Sent),
        })
    }
    async fn resolve_withdraw(
        &self,
        req: WithdrawRequest,
        p: &PendingRef,
    ) -> GatewayResult<Option<Transfer>> {
        let id = p.client_id.clone().unwrap_or_default();
        if *self.later.lock().unwrap() == Later::FoundRejected {
            return Err(self.err(ErrorCode::WithdrawRejected, "вывод найден: отклонён (FAIL)"));
        }
        Ok(match *self.later.lock().unwrap() {
            Later::NotFound => None,
            _ => Some(self.transfer(&req, &format!("id-{id}"), TransferStatus::Pending)),
        })
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        unreachable!()
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> {
        unreachable!()
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        unreachable!()
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        unreachable!()
    }
    async fn subscribe_market(
        &self,
        _: Vec<Asset>,
        _: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        unreachable!()
    }
    async fn quote(&self, _: &Asset, _: Side, _: Decimal) -> GatewayResult<Quote> {
        unreachable!()
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        unreachable!()
    }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> {
        unreachable!()
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        unreachable!()
    }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> {
        unreachable!()
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        unreachable!()
    }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        unreachable!()
    }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> {
        unreachable!()
    }
}
