//! Сверка записанных доказательств подписанного вызова (SwapCtx: dexalot, swaap, renegade) — одна на Dexalot, Swaap и
//! Renegade (Н9: ветки стояли в hashflow/execute.rs prior / failed / record и exec/market_receipt.rs included).
//! Плюс две проверки по всем RFQ сразу: чужой кошелёк записи и «ровно одно доказательство».
//! Кто вызывает: hashflow/execute.rs, exec/market_receipt.rs.
//! От чего зависит: dexalot/receipt.rs, rfq_api/proof.rs, hashflow (same_fill), send/receipt.rs. Настройки: нет.
use crate::{
    core::types::{ChainTx, Side, TradeRequest, TradeResult, TxOutcome},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        pending::PendingRef,
        settlement_intent::SpotFill,
    },
    venues::bsc_dex::{
        ctx::Ctx, dexalot, exec::swap_ctx::SwapCtx, hashflow, num, rfq_api,
        send::receipt::{self, Receipt},
    },
};
use alloy::rpc::types::Log;
use alloy_primitives::{B256, U256};

/// Доказательство подписанного вызова из записи.
#[derive(Clone, Copy)]
pub(in crate::venues::bsc_dex) enum Signed<'a> {
    Dexalot(&'a dexalot::receipt::Saved),
    Api(&'a rfq_api::Saved),
}
impl<'a> Signed<'a> {
    /// Что делает: доказательство записи. Возвращает: None — запись другого источника.
    pub(in crate::venues::bsc_dex) fn of(c: &'a SwapCtx) -> Option<Self> {
        if let Some(s) = c.swaap.as_deref().or(c.renegade.as_deref()) {
            return Some(Self::Api(s));
        }
        c.dexalot.as_deref().map(Self::Dexalot)
    }
    fn name(self) -> &'static str {
        match self {
            Self::Dexalot(_) => "Dexalot",
            Self::Api(_) => "RFQ API",
        }
    }
    fn amounts(self, logs: &[Log]) -> Option<(U256, U256)> {
        match self {
            Self::Dexalot(s) => s.amounts(logs),
            Self::Api(s) => s.amounts(logs),
        }
    }
    /// Что делает: квитанция — исходное поручение кошелька в каноническом блоке. Ошибки: OutcomeUnknown.
    pub(in crate::venues::bsc_dex) async fn included(
        self,
        ctx: &Ctx,
        tx: B256,
        nonce: u64,
        r: &Receipt,
    ) -> GatewayResult<()> {
        match self {
            Self::Dexalot(s) => s.included(ctx, tx, nonce, r).await,
            Self::Api(s) => s.included(ctx, tx, nonce, r).await,
        }
    }
    /// Что делает: nonce исходной транзакции из записи. Ошибки: OutcomeUnknown — факта транзакции в записи нет.
    pub(in crate::venues::bsc_dex) fn nonce(self, ctx: &Ctx, c: &SwapCtx) -> GatewayResult<u64> {
        c.chain.as_ref().map(|t| t.nonce).ok_or_else(|| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("Нет исходного nonce {}", self.name()),
            )
        })
    }
    /// Что делает: откат исходной транзакции подтверждён её квитанцией. Возвращает: нет — и при ошибке узла.
    pub(in crate::venues::bsc_dex) async fn reverted(self, ctx: &Ctx, tx: &ChainTx) -> bool {
        if tx.outcome != TxOutcome::Reverted {
            return false;
        }
        let Ok(Some(r)) = receipt::read(ctx, tx.hash).await else {
            return false;
        };
        r.status.to::<u64>() == 0 && self.included(ctx, tx.hash, tx.nonce, &r).await.is_ok()
    }
    /// Что делает: сумма денег исполненной сделки (покупка — дебет, продажа — выплата) по квитанции.
    /// Возвращает: None — нет транзакции, квитанции или суммы не подтверждены.
    pub(in crate::venues::bsc_dex) async fn gross(self, ctx: &Ctx, t: &TradeResult) -> Option<U256> {
        let tx = t.chain.as_ref()?;
        let r = receipt::read(ctx, tx.hash).await.ok()??;
        self.included(ctx, tx.hash, tx.nonce, &r).await.ok()?;
        let (debit, credit) = self.amounts(&r.logs)?;
        Some(if t.request.side == Side::Buy { debit } else { credit })
    }
    /// Что делает: завершённый шаг сходится с квитанцией: та же транзакция, тот же объём и та же сумма денег.
    /// Принимает: поручение, записанный итог, decimals (монета, деньги), «чем найти» записи.
    /// Ошибки: OutcomeUnknown с «чем найти».
    pub(in crate::venues::bsc_dex) async fn settled(
        self,
        ctx: &Ctx,
        req: &TradeRequest,
        x: &SpotFill,
        decs: Option<(u8, u8)>,
        lookup: &PendingRef,
    ) -> GatewayResult<()> {
        let text = format!(
            "{}: требуется каноническая квитанция исходного платежа",
            self.name()
        );
        self.same(ctx, req, x, decs).await.ok_or_else(|| {
            ctx.err(ErrorCode::OutcomeUnknown, text)
                .pending(lookup.clone())
        })
    }
    async fn same(
        self,
        ctx: &Ctx,
        req: &TradeRequest,
        x: &SpotFill,
        decs: Option<(u8, u8)>,
    ) -> Option<()> {
        let tx = x.trade.chain.as_ref()?;
        let r = receipt::read(ctx, tx.hash).await.ok()??;
        if !hashflow::same_fill(tx, &r) {
            return None;
        }
        self.included(ctx, tx.hash, tx.nonce, &r).await.ok()?;
        let (debit, credit) = self.amounts(&r.logs)?;
        let (asset_dec, cash_dec) = decs?;
        let (asset, cash) = if req.side == Side::Buy {
            (credit, debit)
        } else {
            (debit, credit)
        };
        (num::to_decimal(asset, asset_dec) == Some(x.trade.filled_qty)
            && num::to_decimal(cash, cash_dec) == Some(x.gross_quote))
        .then_some(())
    }
}

/// Что делает: запись сделана другим кошельком или в другой сети. Ошибок нет.
pub(in crate::venues::bsc_dex) fn foreign_wallet(c: &SwapCtx, ctx: &Ctx) -> bool {
    [
        c.dexalot.as_ref().map(|s| s.wallet(ctx)),
        c.swaap.as_ref().map(|s| s.wallet(ctx)),
        c.renegade.as_ref().map(|s| s.wallet(ctx)),
        c.tokenlon.as_ref().map(|s| s.wallet(ctx)),
        c.airswap.as_ref().map(|s| s.wallet(ctx)),
        c.zeroex.as_ref().map(|s| s.wallet(ctx)),
        c.textile.as_ref().map(|s| s.wallet(ctx)),
        c.native_rfq.as_ref().map(|s| s.wallet(ctx)),
        c.epsilon.as_ref().map(|s| s.wallet(ctx)),
        c.raindex.as_ref().map(|s| s.wallet(ctx)),
        c.gladius.as_ref().map(|s| s.wallet(ctx)),
    ]
    .contains(&Some(false))
}

/// Что делает: сколько доказательств RFQ в записи (законно — ровно одно). Ошибок нет.
pub(in crate::venues::bsc_dex) fn count(c: &SwapCtx) -> usize {
    [
        c.rfq.is_some(),
        c.dexalot.is_some(),
        c.swaap.is_some(),
        c.renegade.is_some(),
        c.tokenlon.is_some(),
        c.airswap.is_some(),
        c.zeroex.is_some(),
        c.textile.is_some(),
        c.gladius.is_some(),
        c.raindex.is_some(),
        c.epsilon.is_some(),
        c.native_rfq.is_some(),
    ]
    .into_iter()
    .filter(|v| *v)
    .count()
}
