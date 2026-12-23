//! Запись денежного шага Tristero в «чем найти» (PendingRef.parse.tristero): ключ шага, счёт, ордер (с nonce Permit2),
//! блок отправки — по ним recovery.rs решает исход цепью после перезапуска. Запись делается до публикации подписи
//! (settlement_intent before_send); индекс в памяти — storage/tristero_orders.rs.
//! Ключ — по сделке без объёма: у сделки не больше одного нерешённого ордера. Новая попытка с тем же ключом возможна
//! только после окончательного итога прошлой — та уходит в архив (prior.rs), поручение сверяется с записанным (same).
//! Кто вызывает: check.rs, execute.rs, prior.rs, recovery.rs. От чего зависит: wire.rs, gateway/settlement_intent.rs.
//! Настройки: tristero.settle_margin_s (held).
use super::{accepted, wire::Order};
use crate::{
    core::types::{Side, TradeRequest},
    gateway::pending::PendingRef,
    storage::tristero_orders::{PREFIX, Row},
    venues::bsc_dex::ctx::Ctx,
};
use alloy_primitives::{Address, B256, U256, keccak256};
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
    /// Голова перед публикацией: nonce на ней свободен, исполнение — позже.
    pub start: u64,
    pub digest: B256,
}

/// Что делает: ключ денежного шага сделки. Возвращает: None — нет сети, счёта, контракта монеты или id сделки.
pub(in crate::venues::bsc_dex) fn identity(ctx: &Ctx, r: &TradeRequest) -> Option<String> {
    let chain = ctx.chain_id()?;
    let account = ctx.account.as_deref()?;
    let coin = r.asset.contract?;
    if r.deal_id.is_empty() || r.venue != ctx.venue() {
        return None;
    }
    let step = json!([chain, ctx.place.id, account, coin, r.side, r.deal_id]).to_string();
    Some(format!("{PREFIX}{}", keccak256(step)))
}

/// Что делает: сколько монеты кошелька под живыми подписями (срок с запасом не прошёл). Ордеров нет — ноль, без базы.
pub(super) fn held(ctx: &Ctx, coin: Address) -> U256 {
    let index = &ctx.journal.db().ledger().orders.tristero;
    if index.is_empty() {
        return U256::ZERO;
    }
    let (Some(chain), Some(account)) = (ctx.chain_id(), ctx.account.as_deref()) else { return U256::ZERO };
    let margin = ctx.int("tristero.settle_margin_s").unwrap_or(u64::MAX);
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    index.held((chain, account, coin), now.saturating_sub(margin))
}

/// Что делает: нет ли нечитаемой записи ордера, которая может держать монету (None — любую) этого счёта. Подписывать
/// бот умеет только в сетях accepted.json — в остальных сетях чужая запись никого не держит. Ошибки: причина с ключом.
pub(super) fn readable(ctx: &Ctx, coin: Option<Address>) -> Result<(), String> {
    let index = &ctx.journal.db().ledger().orders.tristero;
    if index.is_empty() {
        return Ok(());
    }
    let (Some(chain), Some(account)) = (ctx.chain_id(), ctx.account.as_deref()) else { return Ok(()) };
    if !accepted::ROWS.iter().any(|r| r.chain == chain) {
        return Ok(());
    }
    match index.unreadable(chain, account, coin) {
        None => Ok(()),
        Some(key) => Err(format!("запись ордера Tristero в учёте не читается ({key}) — подпись может быть жива, монета не продаётся и не выводится; нужна ручная проверка")),
    }
}

/// Что делает: то же ли поручение, что записано (как pancakex/recovery.rs reconcile). Ошибок нет.
pub(super) fn same(saved: &TradeRequest, r: &TradeRequest) -> bool {
    saved.deal_id == r.deal_id
        && saved.asset == r.asset
        && saved.venue == r.venue
        && saved.side == r.side
        && saved.qty == r.qty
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
    /// Что делает: строка индекса в памяти на время до исхода. Принимает: id сделки.
    pub(super) fn row(&self, deal: &str) -> Row {
        Row {
            deal: deal.to_owned(),
            account: self.account.clone(),
            chain: self.order.chain,
            coin: self.order.q.src,
            amount: self.order.amount,
            until: self.order.q.deadline,
            open: true,
        }
    }
}
