//! Файл: venues/bsc_dex/venue_screen.rs
//! Что делает: решение 579, этап 4 (таблица nocex/design-table.md, cc 12; аудит audit/cex-coupling.md п. 12) — данные
//! экранов площадки DEX в режиме Площадки (П, рынка нет): реестр пулов, токены и проверки вселенной, а не пустые
//! рыночные. Вне П и без вселенной — рыночные Parts, как раньше (живой BSC при живом рынке не меняется). Экраны: глубины
//! пулов («Монеты», карточка сигнала — pool_depths, pool_depths_of) и состояние графа маршрутов (dex_graph_state) —
//! вызовы в venue.rs. Ещё в П (суд после критики этапа 4): «Пересобрать граф» — полная пересборка графа ВСЕЛЕННОЙ (её
//! фоновый владелец — pools/universe_pools.rs → graph_owner::ensure на реестре вселенной); классы шага исполнителя —
//! пробы пулов вселенной (exec/executor/pass_view.rs на реестре вселенной). Вне П — прежние тела (venue.rs
//! dex_graph_rebuild; venue_executor.rs executor_classes_market — дословно, сторож Т8).
//! Кто вызывает: venue.rs (pool_depths, pool_depths_of, dex_graph_state, dex_graph_rebuild, dex_executor_classes).
//! От чего зависит: parts.rs, parts_universe.rs (вселенная), resubscribe/place (зеркало режима), pools/{graph_read,
//! graph_alarm}.rs, exec/executor/pass_view.rs.
//! Настройки: dex.graph_background [площадка DEX] — только чтение (тот же выключатель, что у графа рынка).

use crate::core::types::ExecutorClassProof;
use crate::gateway::errors::{ErrorCode, GatewayResult};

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

    /// Что делает: «Пересобрать граф» в П — запрос полной пересборки графа вселенной со сверкой (действующий снимок
    /// работает до замены). Принимает: кто нажал. Ошибки: NotConfigured — dex.graph_background не «да»;
    /// VenueNotConnected — служба вселенной не запускалась или её фонового владельца графа нет.
    pub fn graph_rebuild_place(&self, by: &str) -> GatewayResult<()> {
        if !super::pools::graph_read::background(&self.ctx) {
            let why = "Пересборка графа: dex.graph_background не включена — граф строит расчёт, как раньше";
            return Err(self.ctx.not_set("dex.graph_background", why));
        }
        let Some(u) = self.universe.get() else {
            let why = "Пересборка графа: Площадка (рынка нет) — служба вселенной не запускалась (dex_dex.enabled)";
            return Err(self.ctx.err(ErrorCode::VenueNotConnected, why));
        };
        let bg = u.reg.graph_cache().bg();
        if !bg.started() {
            let why = "Пересборка графа: у вселенной ещё нет фоновой задачи графа (сеанс вселенной не начат)";
            return Err(self.ctx.err(ErrorCode::VenueNotConnected, why));
        }
        bg.request_full(format!("команда «Пересобрать граф» ({by}), граф вселенной"));
        let text = format!("Запрошена полная пересборка графа вселенной DEX ↔ DEX со сверкой ({by})");
        super::pools::graph_alarm::info(&self.ctx, bg, text);
        Ok(())
    }

    /// Что делает: классы шага исполнителя в П — та же сводка exec/executor/pass_view.rs, пулы — реестр вселенной
    /// (screen). Ошибок нет.
    pub fn executor_classes_place(&self) -> Vec<ExecutorClassProof> {
        super::exec::executor::pass_view::proofs(&self.ctx, &self.screen().0)
    }
}
