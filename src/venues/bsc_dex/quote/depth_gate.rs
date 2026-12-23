//! Файл: venues/bsc_dex/quote/depth_gate.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §4, Ф3; таблица Б6, Р3-Б2б, Р4-Н2) — гейт глубины для кругов с
//! СОСТАВНОЙ оценкой базы (bases_liquid.rs Via::Liquid): каждая сторона каждого шага круга — глубокая по книге глубины
//! (глубина в полосе решения 73 в USD-монете сети ≥ dex.min_pool_liquidity_usd; память сторон прохода — cycle_rate.rs
//! Rates::side). Сторона не глубокая или глубина не известна — круг не идёт (составная оценка на мелком пуле завышена —
//! ложный круг, Ф3). Прежние круги (база с путём к якорю) гейт не видят (Р3-Б2): их отсекают прежние гейты (Т10).
//! Тот же гейт — у кругов с пулом, ВПЕРВЫЕ подключённым этапом 3 (пара без хаба, найденная вопросом «все пары монет
//! компоненты» — pools/universe_asks.rs SRC_PAIRS; метка — источник записи uni_on, откат её читает): mark при подключении
//! (pools/universe_attach.rs, и после перезапуска из uni_on), stage3 — есть ли такой пул в круге.
//! Кто вызывает: quote/cycle_bases.rs (choose).
//! От чего зависит: pools/graph.rs, quote/{cycle_rate, route_paths}.rs.
//! Настройки: через книгу глубины — dex.min_pool_liquidity_usd [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use crate::core::types::PoolRef;

use super::super::pools::graph::Graph;
use super::cycle_rate::Rates;
use super::route_paths::RoutePath;

/// Что делает: все стороны шагов круга глубокие (см. шапку). Принимает: граф, курсы прохода (стороны), круг.
/// Возвращает: Ok — проходит; Err(текст причины). Ошибок сверх Err нет.
pub fn deep(g: &Graph, rates: &Rates, path: &RoutePath) -> Result<(), String> {
    for s in &path.steps {
        let r = &s.edge.entry.pool.reference;
        let i = g.edge_ids(s.token_in).iter().copied().find(|&i| {
            let e = g.edge(i);
            e.entry.pool.reference == *r && e.other(s.token_in) == s.token_out
        });
        let ok = i.is_some_and(|i| rates.side(g, i, s.token_in).is_some_and(|x| x.1));
        if !ok {
            return Err(format!("гейт глубины (составная база): сторона пула {r:?} мелкая или глубина не известна"));
        }
    }
    Ok(())
}

/// Пулы, впервые подключённые этапом 3, по площадкам.
static STAGE3: LazyLock<Mutex<HashMap<&'static str, HashSet<PoolRef>>>> = LazyLock::new(Default::default);

/// Что делает: пометить пул «впервые подключён этапом 3» (см. шапку). Ошибок нет.
pub fn mark(venue: &'static str, r: PoolRef) {
    STAGE3.lock().unwrap_or_else(|p| p.into_inner()).entry(venue).or_default().insert(r);
}

/// Что делает: есть ли в круге пул, впервые подключённый этапом 3. Ошибок нет.
pub fn stage3(venue: &'static str, path: &RoutePath) -> bool {
    let g = STAGE3.lock().unwrap_or_else(|p| p.into_inner());
    g.get(venue).is_some_and(|set| path.steps.iter().any(|s| set.contains(&s.edge.entry.pool.reference)))
}
