//! Файл: core/closed_test_venue.rs
//! Что делает: площадка DEX Ethereum для тестов ядра решения 670: котировка по одной цене; продажи сделок `misses` возвращаются как у
//! адаптера после невходов подряд (closed/sale.rs back) столько раз, сколько задано; прочие исполняются сразу; баланс монеты и то, вошла
//! ли прежняя попытка, задаёт тест; продажи сделок `reverts` откатываются в блоке. Составлено по контракту шлюза, не запись.
//! Кто вызывает: core/closed_{flow, repeat, stack}_tests.rs, core/sale_reverted_tests.rs, core/sale_depth_tests.rs. От чего зависит:
//! gateway/{contract, closed_sale}.rs, stack_depth.rs (глубина стека на входе в адаптер). Настроек нет.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rust_decimal::Decimal;
use tokio::sync::mpsc;

use super::stack_depth;
use crate::core::types::*;
use crate::gateway::closed_sale::{self, Why};
use crate::gateway::contract::*;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::gateway::pending::PendingRef;

#[derive(Default)]
pub struct Script {
    pub price: Decimal,
    pub coin: Decimal,
    /// Глубина: больше за раз не продать; None — без предела.
    pub depth: Option<Decimal>,
    /// Сделка → сколько раз ещё вернуть её продажу ядру.
    pub misses: HashMap<String, u32>,
    /// Сделка → сколько раз ещё её продажа откатится в блоке (решение 671).
    pub reverts: HashMap<String, u32>,
    /// Человек просит забрать монету, пока откатывающаяся попытка в полёте.
    pub take: bool,
    /// Невходы возвращаются сразу, а не через 0,1 с.
    pub quick: bool,
    /// Прежняя попытка вошла: адаптер находит её квитанцию.
    pub landed: bool,
    /// Сколько монет продала вошедшая прежняя попытка; None — все.
    pub part: Option<Decimal>,
    /// Сколько раз ещё отклонить по цене продажу за токен сети (решение 770).
    pub token_refused: u32,
    /// Продажи по порядку: сделка, исполнена ли, сколько монет в ордере.
    pub sales: Vec<(String, bool, Decimal)>,
}

#[derive(Clone, Default)]
pub struct Dex(pub Arc<Mutex<Script>>);

/// Текст отказа из хронологии живых сделок 23 и 25.12.2026 (DIA, POWR, BAT; хеш обрезан).
pub const REVERTED: &str = "[свой сборщик: прямой] Обмен откатился в блоке (газ сгорел), tx …";

/// Факт откатившейся транзакции: хеш, nonce и блок — из записи узла BSC (как tests/core_decision_177.rs), исход и газ (0,0001 монеты
/// газа) заданы тестом.
pub fn reverted() -> ChainTx {
    ChainTx {
        hash: "0x84762200f2bce717c0725ffa926d43f57313c8279d38f2c88189deeaa6391df6".parse().unwrap(),
        nonce: 0x383d,
        channels: Vec::new(),
        method: SendMethod::Single,
        outcome: TxOutcome::Reverted,
        block: Some(0x7b7d27d),
        gas_used: Some(180_000),
        gas_bnb: Some(Decimal::new(1, 4)),
        tip_bnb: None, cancel_hash: None, cancel_gas_bnb: None, approve_gas_bnb: None, tip_hash: None, tip_gas_bnb: None,
    }
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Dex {
    fn filled(&self, req: TradeRequest) -> TradeResult {
        TradeResult {
            status: TradeStatus::Filled,
            filled_qty: req.qty,
            avg_price: self.0.lock().unwrap().price,
            request: req,
            fees: Vec::new(),
            venue_ref: "0x670".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
        }
    }
}

#[async_trait::async_trait]
impl Venue for Dex {
    fn id(&self) -> VenueId {
        VenueId("eth_dex".into())
    }
    fn kind(&self) -> VenueKind {
        VenueKind::Dex
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, a: &crate::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        stack_depth::spot("котировка"); let (avg_price, depth) = {
            let s = self.0.lock().unwrap();
            (s.price, s.depth)
        };
        Ok(Quote {
            venue: self.id(),
            asset: a.asset().clone(),
            side,
            qty,
            fillable_qty: depth.map_or(qty, |d| d.min(qty)),
            avg_price,
            costs: Vec::new(),
            route: None,
            signal_route: None,
            pick: None,
            at: chrono::Utc::now(),
            cash: a.cash().clone(),
            raw: None,
        })
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        stack_depth::spot("ордер"); let (miss, revert, take, quick) = {
            let mut s = self.0.lock().unwrap();
            if s.token_refused > 0 && matches!(req.cash, Cash::Token(_)) {
                s.token_refused -= 1;
                s.sales.push((req.deal_id.clone(), false, req.qty));
                return Err(GatewayError::new(ErrorCode::QuoteMismatch, Some(self.id()), "составлено: цена хуже допустимой"));
            }
            let miss = s.misses.get_mut(&req.deal_id).filter(|n| **n > 0).map(|n| *n -= 1).is_some();
            let revert = s.reverts.get_mut(&req.deal_id).filter(|n| **n > 0).map(|n| *n -= 1).is_some();
            s.sales.push((req.deal_id.clone(), !miss && !revert, req.qty));
            (miss, revert, s.take, s.quick)
        };
        if revert && take {
            // Как closed/sale.rs given: просьба пришла, пока попытка была в полёте, и та откатилась.
            let busy = closed_sale::start(&req.deal_id);
            closed_sale::ask(&req.deal_id, "Т");
            closed_sale::hand(&req.deal_id, Why::Missed);
            drop(busy);
            let e = GatewayError::new(ErrorCode::QueueHalted, Some(self.id()), "её забирает человек");
            return Err(e.with_tx(reverted()).swap_reverted());
        }
        if revert {
            return Err(GatewayError::new(ErrorCode::SwapReverted, Some(self.id()), REVERTED).with_tx(reverted()).swap_reverted());
        }
        if !miss {
            return Ok(self.filled(req));
        }
        let busy = closed_sale::start(&req.deal_id);
        tokio::time::sleep(Duration::from_millis(if quick { 0 } else { 100 })).await;
        closed_sale::missed(&req.deal_id, 0, 3);
        closed_sale::hand(&req.deal_id, Why::Missed);
        drop(busy);
        Err(GatewayError::new(ErrorCode::QueueHalted, Some(self.id()), "не вошла 3 раза подряд"))
    }
    async fn resolve_trade(&self, req: TradeRequest, _: &PendingRef) -> GatewayResult<Option<TradeResult>> {
        stack_depth::spot("поиск ордера"); let (landed, part) = {
            let s = self.0.lock().unwrap();
            (s.landed, s.part)
        };
        Ok(landed.then(|| {
            let r = self.filled(req);
            TradeResult { filled_qty: part.unwrap_or(r.filled_qty), ..r }
        }))
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        unused()
    }
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        stack_depth::spot("баланс"); let free = self.0.lock().unwrap().coin;
        Ok(Some(Balance { venue: self.id(), asset: asset.into(), free, locked: Decimal::ZERO }))
    }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> {
        unused()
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
    async fn subscribe_market(&self, _: Vec<crate::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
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
