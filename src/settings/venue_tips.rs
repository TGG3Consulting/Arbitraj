//! Файл: settings/venue_tips.rs
//! Что делает: решение 643 — матрица чаевых площадки DEX (Ethereum, Base, Arbitrum): переключатель и таблица из одного снимка
//! настроек. Разбор и расчёт — те же, что у каналов BSC (tip_matrix.rs). У BSC матрица задаётся по каналам, площадочную там не
//! читает никто: у bsc_dex профиля сети нет.
//! Кто вызывает: core/tip_budget.rs, venues/bsc_dex/closed/tip_rule.rs, venues/bsc_dex/exec/tip_ladder.rs.
//! От чего зависит: store.rs, snapshot.rs, evm_profiles.rs, circle_view.rs. Настройки: send.tip_matrix_enabled, send.tip_matrix
//! [площадка DEX; у кругов — сначала пара «DEX ↔ DEX»].

use std::sync::Arc;

use super::evm_profiles;
use super::scope::Scope;
use super::store::Store;
use super::tip_matrix::Matrix;
use super::venue_dir::DirKind;

impl Store {
    /// Матрица площадки. None — выключена, не задана или сеть не из профилей (BSC). Ошибок нет.
    pub fn venue_tips(&self, venue: &str) -> Option<Arc<Matrix>> {
        evm_profiles::configured(self, venue)?;
        let scope = Scope::Venue(venue.into());
        let values = self.cache.load();
        // Решение 667: у кругов DEX ↔ DEX — свой переключатель и своя матрица пары; чего нет у пары — от площадки.
        let pair = Scope::VenueDir(DirKind::DexDex.key().into());
        let own = |name| self.is_circle().then(|| values.get(name, &pair)).flatten();
        if !own("send.tip_matrix_enabled").or_else(|| values.get("send.tip_matrix_enabled", &scope))?.as_bool()? {
            return None;
        }
        let table = self.is_circle().then(|| values.tip_matrix(&pair)).flatten();
        table.or_else(|| values.tip_matrix(&scope))
    }
}
