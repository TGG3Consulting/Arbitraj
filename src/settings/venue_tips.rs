//! Файл: settings/venue_tips.rs
//! Что делает: решение 643 — матрица чаевых площадки DEX (Ethereum, Base, Arbitrum): переключатель и таблица из одного снимка
//! настроек. Разбор и расчёт — те же, что у каналов BSC (tip_matrix.rs). У BSC матрица задаётся по каналам, площадочную там не
//! читает никто: у bsc_dex профиля сети нет.
//! Кто вызывает: core/tip_budget.rs, venues/bsc_dex/closed/tip_rule.rs, venues/bsc_dex/exec/tip_ladder.rs.
//! От чего зависит: store.rs, snapshot.rs, evm_profiles.rs. Настройки: send.tip_matrix_enabled, send.tip_matrix [площадка DEX].

use std::sync::Arc;

use super::evm_profiles;
use super::scope::Scope;
use super::store::Store;
use super::tip_matrix::Matrix;

impl Store {
    /// Матрица площадки. None — выключена, не задана или сеть не из профилей (BSC). Ошибок нет.
    pub fn venue_tips(&self, venue: &str) -> Option<Arc<Matrix>> {
        evm_profiles::configured(self, venue)?;
        let scope = Scope::Venue(venue.into());
        let values = self.cache.load();
        if !values.get("send.tip_matrix_enabled", &scope)?.as_bool()? {
            return None;
        }
        values.tip_matrix(&scope)
    }
}
