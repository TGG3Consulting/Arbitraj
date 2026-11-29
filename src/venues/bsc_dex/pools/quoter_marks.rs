//! Файл: venues/bsc_dex/pools/quoter_marks.rs
//! Что делает: сколько сторон пула (0, 1, 2) прошли сверку с квотером — для отбора рёбер графа маршрутов (задача
//! settle-base-quoter2, 29.11.2026). Граф оставляет на пару токенов не больше dex.route_max_pools_per_edge рёбер
//! (pools/graph.rs build, pools/graph_work.rs refresh); раньше — самые глубокие без учёта допуска, и пока они не были
//! сверены, пара в графе оставалась без допущенного пути, хотя сверенный пул пары был (живой бот Base 29.11.2026:
//! «нет допущенного пути … сторона пула ещё не сверена с квотером», классика при этом исполнима). Теперь порядок топа:
//! больше сверенных сторон — раньше, затем глубже, затем ссылка пула. Число и смысл dex.route_max_pools_per_edge те же;
//! допуск к котировке не меняется — его по-прежнему проверяет quote/select.rs на каждом хопе.
//! «Сверена» = итог стороны «прошла» и сторона не на паузе (check/quoter_sides.rs) — та же часть допуска select.rs
//! usable_with, что меняется сверкой. Прочие части допуска (газ, налог, крючок) ранг не трогают.
//! Смена числа (check/quoter_one.rs → Registry::set_verified) отмечает пул изменённым через Registry::update — версия
//! реестра растёт (кэш графа, graph_cache.rs) и пул попадает в набор фонового владельца графа (graph_changes.rs), пара
//! пересобирается.
//! Кто вызывает: pools/registry.rs (поле и доступ), check/quoter_one.rs (запись), pools/graph.rs, pools/graph_eval.rs
//! (чтение), pools/registry_frozen.rs (копия на момент снимка).
//! От чего зависит: core/types (PoolRef).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::core::types::PoolRef;

/// Пул → число сверенных сторон. Нет записи — 0. Дешёво клонируется (общая карта).
#[derive(Clone, Default)]
pub struct Marks(Arc<RwLock<HashMap<PoolRef, u8>>>);

impl Marks {
    /// Число сверенных сторон пула (нет записи — 0). Ошибок нет.
    pub fn get(&self, r: &PoolRef) -> u8 {
        let m = self.0.read().unwrap_or_else(|p| p.into_inner());
        m.get(r).copied().unwrap_or(0)
    }

    /// Записывает число. Возвращает: сменилось ли. Ошибок нет.
    pub fn set(&self, r: &PoolRef, n: u8) -> bool {
        let mut m = self.0.write().unwrap_or_else(|p| p.into_inner());
        let was = if n == 0 {
            m.remove(r)
        } else {
            m.insert(r.clone(), n)
        };
        was.unwrap_or(0) != n
    }

    /// Копия чисел для набора пулов (замороженный реестр — значения на момент снимка, без общей карты). Ошибок нет.
    pub fn subset<'a>(&self, refs: impl Iterator<Item = &'a PoolRef>) -> Marks {
        let m = self.0.read().unwrap_or_else(|p| p.into_inner());
        let out: HashMap<PoolRef, u8> = refs
            .filter_map(|r| m.get(r).map(|n| (r.clone(), *n)))
            .collect();
        Marks(Arc::new(RwLock::new(out)))
    }
}

impl super::registry::Registry {
    /// Сверенные стороны пулов (см. шапку). Ошибок нет.
    pub fn verified(&self) -> &Marks {
        &self.verified
    }

    /// Записывает число сверенных сторон пула; сменилось — пул отмечается изменённым (Registry::update без изменения
    /// записи: версия реестра растёт, фоновый граф получает пул в набор изменённых — пара пересобирается). Поколение
    /// состояния пула не меняется (state_gen — только при смене состояния). Принимает: пул, число. Ошибок нет.
    pub fn set_verified(&self, r: &PoolRef, n: u8) {
        if self.verified.set(r, n) {
            self.update(r, |_| ());
        }
    }
}
