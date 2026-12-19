//! Файл: venues/bsc_dex/venue_screen.rs
//! Что делает: решение 579, этап 4 (таблица nocex/design-table.md, cc 12; аудит audit/cex-coupling.md п. 12) — данные
//! экранов площадки DEX в режиме Площадки (П, рынка нет): реестр пулов, токены и проверки вселенной, а не пустые
//! рыночные. Вне П и без вселенной — рыночные Parts, как раньше (живой BSC при живом рынке не меняется). Экраны: глубины
//! пулов («Монеты», карточка сигнала — pool_depths, pool_depths_of) и состояние графа маршрутов (dex_graph_state) —
//! вызовы в venue.rs. Классы исполнителя (dex_executor_classes) — под сторожем Т8 (тело не меняется), в П показывают
//! записи приёмки без проб пулов рынка.
//! Кто вызывает: venue.rs (pool_depths, pool_depths_of, dex_graph_state).
//! От чего зависит: parts.rs, parts_universe.rs (вселенная), resubscribe/place (зеркало режима).
//! Настройки: нет.

use super::check::state::Checks;
use super::parts::Parts;
use super::pools::registry::Registry;
use super::tokens::Tokens;

impl Parts {
    /// Что делает: реестр, токены и проверки для экранов (см. шапку). Возвращает: в П при созданной вселенной — её;
    /// иначе — рыночные. Ошибок нет.
    pub fn screen(&self) -> (Registry, Tokens, Checks) {
        if self.place.is_p()
            && let Some(u) = self.universe.get()
        {
            return (u.reg.clone(), u.tokens.clone(), u.checks.clone());
        }
        (self.registry.clone(), self.tokens.clone(), self.checks.clone())
    }
}
