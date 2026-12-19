//! Файл: venues/bsc_dex/pools/dex_off.rs
//! Что делает: решение 583 (часть G) — dex.pool_enabled на лету. Подписка выключенную DEX не снимает (её пулы остаются в
//! реестре до пересборки подписки), а select отсекает их только на каждом хопе (pools/dex_rules.rs still): в графе они
//! занимали места пар и отбор кругов DEX ↔ DEX. Теперь:
//! - `off` — DEX выключена ЯВНО (dex.pool_enabled = нет); пулы такой DEX не идут в граф (pools/graph.rs build,
//!   pools/graph_eval.rs eval), не пробуются (check/taxes_util.rs probe_pools) и не сверяются с квотером
//!   (check/quoter_one.rs run_one — прежний итог остаётся, квотер не зовётся);
//! - `list` — выключенные DEX строкой; она — часть graph_cache::graph_settings (ключ кэша сборки переднего плана и basis
//!   снимка фонового владельца, graph_basis.rs): смена dex.pool_enabled → полная пересборка (владелец будится по WATCH,
//!   graph_owner.rs). Пока сборка идёт — старый снимок, select отсекает (как раньше); включили — пулы вернулись.
//!
//! Не задана dex.pool_enabled — не «выключена» здесь: такую DEX не подписывает connection.rs, select её отвергает (classify).
//! Кто вызывает: pools/graph_cache.rs, pools/graph.rs, pools/graph_eval.rs, check/taxes_util.rs, check/quoter_one.rs.
//! От чего зависит: ctx.rs, settings (Store::all, generation, same).
//! Настройки: dex.pool_enabled [DEX].

use std::sync::Mutex;

use crate::settings::scope::Scope;
use crate::settings::store::Store;

use super::super::ctx::Ctx;

/// Имя настройки включателя DEX.
pub const NAME: &str = "dex.pool_enabled";

/// Память строки list: хранилище, поколение настроек, строка (пересчёт — только при смене поколения).
static LAST: Mutex<Option<(Store, u64, String)>> = Mutex::new(None);

/// DEX выключена явно (dex.pool_enabled = нет). Принимает: окружение, id DEX. Ошибок нет: не задана — не выключена.
pub fn off(ctx: &Ctx, id: &str) -> bool {
    matches!(ctx.dex_flag(NAME, id), Ok(false))
}

/// Выключенные DEX строкой (id по возрастанию через запятую; нет — пусто). Пересчёт — раз на поколение настроек
/// (ctx.settings.generation), без него — из памяти. Ошибок нет.
pub fn list(ctx: &Ctx) -> String {
    let generation = ctx.settings.generation();
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((s, g, text)) = last.as_ref()
        && *g == generation
        && s.same(&ctx.settings)
    {
        return text.clone();
    }
    let mut ids: Vec<String> = ctx
        .settings
        .all()
        .into_iter()
        .filter_map(|(n, scope, v)| match scope {
            Scope::Dex(id) if n == NAME && v.as_bool() == Some(false) => Some(id),
            _ => None,
        })
        .collect();
    ids.sort();
    ids.dedup();
    let text = ids.join(",");
    *last = Some((ctx.settings.clone(), generation, text.clone()));
    text
}
