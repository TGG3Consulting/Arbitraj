//! Файл: venues/bsc_dex/quote/cycle_rank_parts.rs
//! Что делает: части отбора кругов DEX ↔ DEX (quote/cycle_rank.rs) — итог отбора по базовой (Ranked, решение 583: + счётчики
//! оценки сторон и пулы «ждёт») и ключ цикла для порядка при равенстве (key). Вынесено без изменений (решение 583, критика
//! реализации В3: старые большие файлы — нетто не больше прежнего); пути прежние — cycle_rank.rs `pub use`.
//! Кто вызывает: quote/cycle_rank.rs, quote/cycle_tally.rs, quote/cycle_enum.rs.
//! От чего зависит: pools/graph.rs, quote/route_paths.rs, core/types (PoolRef).
//! Настройки: нет.

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::PoolRef;

use super::super::pools::graph::Graph;
use super::route_paths::RoutePath;

/// Итог отбора по одной базовой монете.
pub struct Ranked {
    /// Отобранные циклы, лучшие первыми.
    pub paths: Vec<RoutePath>,
    /// Курс круга каждого отобранного (тот же порядок).
    pub rates: Vec<Decimal>,
    /// Сколько циклов просмотрено перебором.
    pub seen: u64,
    /// Из них с курсом круга > 1.
    pub above_one: u64,
    /// Из них все стороны пулов глубокие.
    pub deep: u64,
    /// Из них глубокие с курсом круга > 1.
    pub deep_above_one: u64,
    /// Наибольший курс круга среди просмотренных.
    pub best: Option<Decimal>,
    /// Наибольший курс круга среди глубоких.
    pub best_deep: Option<Decimal>,
    /// Циклов без курса (у ребра нет цены или комиссии) — в отбор не идут.
    pub unrated: u64,
    /// Перебор остановлен пределом dex_dex.rank_max_cycles (отбор — из просмотренных).
    pub capped: bool,
    /// Решение 583 (F): кругов с плохой стороной (в отбор не идут) и первая причина.
    pub bad: u64,
    pub bad_example: Option<String>,
    /// Решение 583 (F): кругов с ждущей стороной (без плохих); пулы ждущих сторон отобранных — ярус 0 пробы.
    pub waiting: u64,
    pub wait_pools: Vec<(PoolRef, Address)>,
}

/// Ключ цикла для порядка при равенстве: байты ссылки пула и токена входа каждого шага. Ошибок нет.
pub fn key(g: &Graph, hops: &[(usize, Address)]) -> Vec<u8> {
    let mut k = Vec::new();
    for &(i, token_in) in hops {
        match &g.edge(i).entry.pool.reference {
            PoolRef::Contract(a) => {
                k.push(0);
                k.extend_from_slice(a.as_slice());
            }
            PoolRef::Singleton { manager, id } => {
                k.push(1);
                k.extend_from_slice(manager.as_slice());
                k.extend_from_slice(id.as_slice());
            }
            PoolRef::Member { contract, coin } => {
                k.push(2);
                k.extend_from_slice(contract.as_slice());
                k.extend_from_slice(coin.as_slice());
            }
            PoolRef::Multi {
                contract,
                token0,
                token1,
            } => {
                k.push(3);
                k.extend_from_slice(contract.as_slice());
                k.extend_from_slice(token0.as_slice());
                k.extend_from_slice(token1.as_slice());
            }
        }
        k.extend_from_slice(token_in.as_slice());
    }
    k
}
