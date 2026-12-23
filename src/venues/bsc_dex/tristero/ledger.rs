//! Запись денежного шага Tristero в «чем найти» (PendingRef.parse.tristero): ключ шага, счёт, ордер (с nonce Permit2),
//! блок отправки — по ним recovery.rs решает исход цепью после перезапуска. Запись делается до публикации подписи
//! (settlement_intent before_send).
//! Кто вызывает: execute.rs, recovery.rs. От чего зависит: wire.rs, gateway/settlement_intent.rs. Настройки: нет.
use super::wire::Order;
use crate::{
    core::types::{Side, TradeRequest},
    gateway::{pending::PendingRef, settlement_intent as intent},
    venues::bsc_dex::ctx::Ctx,
};
use alloy_primitives::{B256, keccak256};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::venues::bsc_dex) struct Marker {
    pub key: String,
    pub account: String,
    pub order: Order,
    pub side: Side,
    pub qty: Decimal,
    pub decimals: (u8, u8),
    /// Блок, с которого ищутся переводы кошелька (голова перед публикацией).
    pub start: u64,
    pub digest: B256,
}

/// Что делает: ключ денежного шага (как pancakex/ledger.rs identity: текущий ключ шага или хеш сделки).
/// Возвращает: None — нет сети, счёта, контракта монеты или id сделки.
pub(in crate::venues::bsc_dex) fn identity(ctx: &Ctx, r: &TradeRequest) -> Option<String> {
    let chain = ctx.chain_id()?;
    let account = ctx.account.as_deref()?;
    let coin = r.asset.contract?;
    if r.deal_id.is_empty() || r.venue != ctx.venue() {
        return None;
    }
    Some(intent::current_key().unwrap_or_else(|| {
        format!("tristero/{}", keccak256(json!([chain, ctx.place.id, account, coin, r.side, r.deal_id]).to_string()))
    }))
}

impl Marker {
    /// Что делает: «чем найти» с этой записью (client_id — digest подписи).
    pub(super) fn pending(&self) -> PendingRef {
        PendingRef { client_id: Some(self.digest.to_string()), parse: Some(json!({"tristero": self})), ..Default::default() }
    }
    /// Что делает: запись из «чем найти». Возвращает: None — не Tristero или digest не сходится с ордером.
    pub(super) fn read(p: &PendingRef) -> Option<Self> {
        let m: Self = serde_json::from_value(p.parse.as_ref()?.get("tristero")?.clone()).ok()?;
        (p.client_id.as_deref()?.parse::<B256>().ok()? == m.digest && m.order.digest() == m.digest).then_some(m)
    }
}
