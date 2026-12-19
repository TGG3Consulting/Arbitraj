//! Файл: venues/bsc_dex/quote/depth_gate.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §4, Ф3; таблица Б6, Р3-Б2б, Р4-Н2) — гейт глубины для кругов с
//! СОСТАВНОЙ оценкой базы (bases_liquid.rs Via::Liquid): каждая сторона каждого шага круга — глубокая по книге глубины
//! (глубина в полосе решения 73 в USD-монете сети ≥ dex.min_pool_liquidity_usd; память сторон прохода — cycle_rate.rs
//! Rates::side). Сторона не глубокая или глубина не известна — круг не идёт (составная оценка на мелком пуле завышена —
//! ложный круг, Ф3). Прежние круги (база с путём к якорю) гейт не видят (Р3-Б2): их отсекают прежние гейты (Т10).
//! Пулы, впервые подключённые этапом 3 (метка stage3 в uni_on, design §4), появятся с вопросами «пара есть?» всем парам
//! (таблица pg 4) — гейт для них подключается тем же вызовом (docs/TASKS.md).
//! Кто вызывает: quote/cycle_bases.rs (choose).
//! От чего зависит: pools/graph.rs, quote/{cycle_rate, route_paths}.rs.
//! Настройки: через книгу глубины — dex.min_pool_liquidity_usd [площадка DEX].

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
