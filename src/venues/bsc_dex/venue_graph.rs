//! Файл: venues/bsc_dex/venue_graph.rs
//! Что делает: решение 308 — команда «Пересобрать граф» (Venue::dex_graph_rebuild): полная пересборка графа маршрутов
//! со сверкой — действующий снимок работает до замены. Тело перенесено из venue.rs дословно (решение 579, этап 3, Н9:
//! venue.rs нетто ≤ 0 строк); поведение то же.
//! Кто вызывает: venue.rs (impl Venue — dex_graph_rebuild).
//! От чего зависит: pools/{graph_read, graph_alarm}.rs, pools/graph.rs (кэш графа реестра).
//! Настройки: dex.graph_background [площадка DEX].

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::BscDex;
use super::pools;

impl BscDex {
    /// Что делает: пересборка графа (см. шапку). Принимает: кто нажал. Ошибки: NotConfigured — dex.graph_background не
    /// «да»; VenueNotConnected — DEX не подписан на рынок (фонового владельца нет).
    pub(super) fn graph_rebuild(&self, by: &str) -> GatewayResult<()> {
        let p = &self.p;
        if !pools::graph_read::background(&p.ctx) {
            return Err(p.ctx.not_set(
                "dex.graph_background",
                "Пересборка графа: dex.graph_background не включена — граф строит расчёт, как раньше",
            ));
        }
        let bg = p.registry.graph_cache().bg();
        if !bg.started() {
            return Err(p.ctx.err(
                ErrorCode::VenueNotConnected,
                "Пересборка графа: DEX не подписан на рынок — фоновой задачи графа нет",
            ));
        }
        bg.request_full(format!("команда «Пересобрать граф» ({by})"));
        pools::graph_alarm::info(
            &p.ctx,
            bg,
            format!("Запрошена полная пересборка графа маршрутов со сверкой ({by})"),
        );
        Ok(())
    }
}
