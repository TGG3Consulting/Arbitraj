//! Файл: venues/bsc_dex/venue_module.rs
//! Что делает: решение 610 — реализация gateway/modules.rs (размещение модулей рынка) адаптером DEX для кошелька
//! окружения (Ctx::bound): оценка и запись адреса — класс Check, размещение — Trade (как заёмщик, venue_flash.rs).
//! Кто вызывает: venue.rs (Venue::modules), api/modules.rs. От чего зависит: exec/module/{deploy, reserve}.rs, cycle_parts.rs.
//! Настройки: через вызываемые.

use alloy_primitives::Address;
use async_trait::async_trait;

use crate::gateway::errors::GatewayResult;
use crate::gateway::modules::{ModuleDeployReq, ModulePlaced, ModuleQuote, ModuleReserve, ModuleReserveReq, Modules};
use crate::gateway::urgency::{Urgency as Class, scope};

use super::BscDex;
use super::exec::module::{deploy, reserve};

#[async_trait]
impl Modules for BscDex {
    async fn quote(&self, dex: &str) -> GatewayResult<ModuleQuote> {
        self.p.ctx.bound()?;
        let (_, env) = self.p.cycle_way()?; // Решение 579 (cc 4): в П — окружение циклов, иначе прежнее env.
        scope(Class::Check, deploy::quote(&self.p.ctx, &env, dex)).await
    }

    async fn deploy(&self, r: ModuleDeployReq) -> GatewayResult<ModulePlaced> {
        self.p.ctx.bound()?;
        let (_, env) = self.p.cycle_way()?;
        scope(Class::Trade, deploy::deploy(&self.p.ctx, (&env, &self.p.nonces), &r)).await
    }

    async fn record(&self, dex: &str, address: Address) -> GatewayResult<ModulePlaced> {
        scope(Class::Check, deploy::record(&self.p.ctx, dex, address)).await
    }

    async fn reserve(&self, dex: &str) -> GatewayResult<ModuleReserve> {
        self.p.ctx.bound()?;
        scope(Class::Check, reserve::get(&self.p.ctx, dex)).await
    }

    async fn move_reserve(&self, r: ModuleReserveReq) -> GatewayResult<ModulePlaced> {
        self.p.ctx.bound()?;
        let (_, env) = self.p.cycle_way()?;
        scope(Class::Trade, reserve::change(&self.p.ctx, (&env, &self.p.nonces), &r)).await
    }
}
