//! Файл: venues/bsc_dex/venue_flash.rs
//! Что делает: решение 566 (проект 4.5, 4.9; Б3, 14.3) — методы адаптера для заёмщика FlashCycle кошелька окружения
//! (реализация объявлений шлюза dex_borrower_quote / dex_borrower_deploy / check_borrower; venue.rs — вызовы) и сухая
//! сделка цикла займа (dex_dry_cycle при cycle.flash). Оценка — класс Check, развёртывание — Trade (как исполнитель,
//! venue.rs dex_executor_*); действие с деньгами — только кошельком счёта (Ctx::bound) и по подтверждению человека.
//! Решение 579 (этап 2, cc 4): заёмщик — cycle_parts.rs cycle_way (в П — котировка и окружение циклов, иначе прежние).
//! Кто вызывает: venue.rs.
//! От чего зависит: exec/flash/{deploy, onchain}.rs, exec/cycle_dry_flash.rs, parts.rs.
//! Настройки: через вызываемые — dex.native_wrapped, dex.executor_deploy_version, dex_dex.lenders, send.*.

use alloy_primitives::Address;

use crate::core::types::{CycleTradeRequest, DexDrySwap, ExecutorDeployQuote, ExecutorDeployed};
use crate::gateway::contract::ConnectionCheck;
use crate::gateway::errors::GatewayResult;
use crate::gateway::urgency::{Urgency as Class, scope};

use super::BscDex;
use super::exec;

impl BscDex {
    /// Что делает: оценка развёртывания заёмщика (ничего не отправляет). Ошибки: кошелёк не выбран, ключ, каналы, узел.
    pub(super) async fn borrower_quote(&self) -> GatewayResult<ExecutorDeployQuote> {
        self.p.ctx.bound()?;
        let (q, env) = self.p.cycle_way()?; // Решение 579 (cc 4): в П — путь циклов, иначе прежние quoting / env.
        scope(Class::Check, exec::flash::deploy::quote(&q, &env)).await
    }

    /// Что делает: развёртывание заёмщика по подтверждению (SHA-256 и обёртка из оценки). Ошибки: как flash::deploy.
    pub(super) async fn borrower_deploy(&self, sha256: String, wnative: Address) -> GatewayResult<ExecutorDeployed> {
        self.p.ctx.bound()?;
        let (q, env) = self.p.cycle_way()?; // Решение 579 (cc 4): в П — путь циклов, иначе прежние quoting / env.
        scope(Class::Trade, exec::flash::deploy::deploy(&q, &env, &self.p.nonces, (&sha256, wnative))).await
    }

    /// Что делает: «Проверить подключение» заёмщика кошелька окружения. Ошибок нет: причина — в details.
    pub(super) async fn borrower_check(&self) -> ConnectionCheck {
        scope(Class::Check, exec::flash::onchain::probe(&self.p.ctx)).await
    }

    /// Что делает: сухая сделка цикла займа (через исполнитель — код заёмщика подставляется всегда). Ошибки: решение 579
    /// (Р3) — в П вселенная не идёт (cycle_parts.rs cycle_q); иначе отказ — причиной в итоге.
    pub(super) async fn dry_flash(&self, req: CycleTradeRequest, virtual_code: bool) -> GatewayResult<DexDrySwap> {
        let q = self.p.cycle_q()?; // Этап 5: как dex_dry_cycle — граф циклов (вселенная).
        Ok(scope(Class::Check, exec::cycle_dry_flash::run(&q, req, virtual_code)).await)
    }
}
