//! Файл: core/return_wait_tests/venue.rs
//! Что делает: проверка механизма, не запись — синтетические площадки решения 681: отправитель (DEX) отвечает на вывод по
//! списку, получатель (биржа) отдаёт баланс из ячейки и зачисляет вывод после нескольких опросов. Запоминает, стоял ли у
//! сделки признак «возврат готовится» в самый миг запроса вывода. Проверено только тестами.
//! Кто вызывает: core/return_wait_tests/mod.rs. От чего зависит: gateway/contract.rs, core/return_prep.rs.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::types::*;
use crate::gateway::{contract::*, errors::*, events::MarketEvent};

/// Ответ отправителя на один запрос вывода.
pub enum Reply {
    /// Принят и отправлен.
    Sent,
    /// Отказ с этим кодом.
    Fail(ErrorCode),
    /// Не попал в блок: факт транзакции есть, отмены не было.
    Loose,
    /// Ответа нет никогда.
    Hang,
    Panic,
}

/// Запрос вывода: сделка, стоял ли признак, сколько монет было тогда свободно у получателя.
pub struct Call {
    pub deal: String,
    pub flagged: bool,
    pub free: Decimal,
}

/// Общее состояние двух площадок.
#[derive(Default)]
pub struct Stage {
    pub replies: Mutex<VecDeque<Reply>>,
    pub calls: Mutex<Vec<Call>>,
    pub free: Mutex<Decimal>,
    pub locked: Mutex<Decimal>,
    /// Столько станет locked у получателя сразу после следующего запроса вывода.
    pub lock_after: Mutex<Option<Decimal>>,
    /// Сколько раз прочитан баланс получателя.
    pub reads: AtomicUsize,
    /// Хеш → сколько придёт, через сколько опросов, пришло ли.
    road: Mutex<HashMap<String, (Decimal, u32, bool)>>,
}

/// Через сколько опросов вывод зачислен.
const ROAD: u32 = 10;
/// Хеши — разные у всех тестов процесса.
static HASH: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct Place {
    pub id: &'static str,
    pub kind: VenueKind,
    pub stage: Arc<Stage>,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Place {
    fn moved(&self, asset: &Asset, amount: Decimal, tx: &str, status: TransferStatus) -> Transfer {
        Transfer {
            venue: VenueId(self.id.into()),
            asset: asset.clone(),
            network: "BSC".into(),
            amount,
            status,
            venue_ref: tx.into(),
            tx_hash: Some(tx.into()),
            fee: None,
            updated_at: chrono::Utc::now(),
        }
    }

    fn refusal(&self, code: ErrorCode) -> GatewayError {
        GatewayError::new(code, Some(VenueId(self.id.into())), "составлено тестом")
    }
}

/// Факт транзакции, не попавшей в блок, без отмены.
pub fn loose_tx() -> ChainTx {
    ChainTx {
        hash: alloy_primitives::B256::repeat_byte(7),
        nonce: 1,
        channels: vec![],
        method: SendMethod::Single,
        outcome: TxOutcome::NotIncluded,
        block: None,
        gas_used: None,
        gas_bnb: None,
        tip_bnb: None,
        cancel_hash: None,
        cancel_gas_bnb: None,
        approve_gas_bnb: None,
        tip_hash: None,
        tip_gas_bnb: None,
    }
}

#[async_trait::async_trait]
impl Venue for Place {
    fn id(&self) -> VenueId {
        VenueId(self.id.into())
    }
    fn kind(&self) -> VenueKind {
        self.kind
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        let s = &self.stage;
        {
            let call = Call {
                deal: req.deal_id.clone(),
                flagged: crate::core::return_prep::waiting(&req.deal_id, &VenueId("mexc".into())),
                free: *s.free.lock().unwrap(),
            };
            s.calls.lock().unwrap().push(call);
        }
        if let Some(x) = s.lock_after.lock().unwrap().take() {
            *s.locked.lock().unwrap() = x;
        }
        let reply = s.replies.lock().unwrap().pop_front().unwrap_or(Reply::Sent);
        match reply {
            Reply::Sent => {
                let tx = format!("0x{:064x}", HASH.fetch_add(1, Ordering::Relaxed));
                s.road.lock().unwrap().insert(tx.clone(), (req.amount, ROAD, false));
                Ok(self.moved(&req.asset, req.amount, &tx, TransferStatus::Sent))
            }
            Reply::Fail(code) => Err(self.refusal(code)),
            Reply::Loose => Err(self.refusal(ErrorCode::TxNotIncluded).with_tx(loose_tx())),
            Reply::Hang => std::future::pending().await,
            Reply::Panic => panic!("стенд: паника внутри вывода"),
        }
    }
    async fn withdrawal_status_for(&self, t: &Transfer) -> GatewayResult<Transfer> {
        Ok(t.clone())
    }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.stage.reads.fetch_add(1, Ordering::SeqCst);
        let (free, locked) = (*self.stage.free.lock().unwrap(), *self.stage.locked.lock().unwrap());
        // Ответ идёт не мгновенно: за это время соседняя сделка успевает сменить состояние.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let one = |n: u8| Balance { venue: self.id(), asset: super::ticker(n), free, locked };
        Ok((0..=super::COINS).map(one).collect())
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        Ok("стенд".into())
    }
    async fn deposit_status(&self, a: &Asset, tx: &str) -> GatewayResult<Transfer> {
        let mut road = self.stage.road.lock().unwrap();
        let Some((q, left, landed)) = road.get_mut(tx) else { return Err(self.refusal(ErrorCode::DepositNotCredited)) };
        if *left > 0 {
            *left -= 1;
            return Err(self.refusal(ErrorCode::DepositNotCredited));
        }
        if !std::mem::replace(landed, true) {
            *self.stage.free.lock().unwrap() += *q;
        }
        Ok(self.moved(a, *q, tx, TransferStatus::Credited))
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<crate::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn quote(&self, _: &crate::core::types::Pair, _: Side, _: Decimal) -> GatewayResult<Quote> { unused() }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}
