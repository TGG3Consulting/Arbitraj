//! Файл: venues/bsc_dex/venue_allow.rs
//! Что делает: решение 586 — реализация gateway/allowances.rs (экран «Разрешения») адаптером DEX для кошелька окружения
//! (Ctx::bound): список — класс Check, отзыв — Trade (как развёртывание заёмщика, venue_flash.rs); действие с деньгами —
//! только кошельком счёта и по подтверждению человека.
//! Кто вызывает: venue.rs (Venue::allowances), api/allowances.rs. От чего зависит: allow/{read, revoke}.rs, parts.rs.
//! Настройки: через вызываемые.

use alloy_primitives::Address;
use async_trait::async_trait;

use crate::gateway::allowances::{AllowanceList, AllowanceUse, Allowances, OpenDeals, OpenNow, RevokeQuote, RevokeReq, Revoked};
use crate::gateway::errors::GatewayResult;
use crate::gateway::urgency::{Urgency as Class, scope};

use super::BscDex;
use super::allow::{read, revoke};
use super::wallet::signer;

#[async_trait]
impl Allowances for BscDex {
    async fn list(&self, uses: Vec<AllowanceUse>, open: OpenDeals, check: Option<Address>) -> GatewayResult<AllowanceList> {
        let ctx = &self.p.ctx;
        ctx.bound()?;
        let owner = signer::address(ctx)?;
        // Один список за раз: повторный запрос ждёт первый, а не удваивает чтения узла.
        static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = ONE.lock().await;
        scope(Class::Check, read::list(ctx, (&self.p.registry, &self.p.tokens), owner, &uses, open, check)).await
    }

    async fn revoke_quote(&self, r: RevokeReq, open: OpenNow<'_>) -> GatewayResult<RevokeQuote> {
        self.p.ctx.bound()?;
        let env = self.p.env();
        scope(Class::Check, revoke::quote(&self.p.ctx, &env, &self.p.registry, &r, open)).await
    }

    async fn revoke(&self, r: RevokeReq, open: OpenNow<'_>) -> GatewayResult<Revoked> {
        self.p.ctx.bound()?;
        let env = self.p.env();
        scope(Class::Trade, revoke::revoke(&self.p.ctx, (&env, &self.p.nonces), &self.p.registry, &r, open)).await
    }
}
