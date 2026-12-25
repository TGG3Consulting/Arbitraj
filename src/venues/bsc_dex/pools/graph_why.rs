//! Файл: venues/bsc_dex/pools/graph_why.rs
//! Что делает: решение 668 — почему пулы вселенной не попали в граф кругов: счёт по причинам на последней сборке графа.
//! До этого итог прохода показывал только число рёбер, и отсев из 175 тысяч подключённых в три тысячи был не виден.
//! Причину ставит оценка пула (graph_eval.rs), счёт ведёт карта графа при каждой смене записи (graph_work.rs) — обхода
//! всех пулов нет. Отдаёт только вселенная; рынок итог не публикует и замка не берёт.
//! Кто вызывает: pools/{graph_eval, graph_work, graph_round, graph_full}.rs, quote/cycle_uni_find.rs.
//! От чего зависит: ctx.rs, pools/{graph, registry, dex_off}.rs. Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use alloy_primitives::Address;
use serde_json::{Value, json};

use super::super::ctx::Ctx;
use super::super::fast_hash::FastMap;
use super::graph::Graph;
use super::registry::Entry;

/// Итог оценки пула.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Why {
    /// Кандидат ребра (в граф — не больше dex.route_max_pools_per_edge на пару).
    #[default]
    Good,
    /// Состояние недостоверно (ждёт перечитывания).
    Invalid,
    /// Спит: слушается только добавление ликвидности (pools/depth.rs).
    Asleep,
    /// Вид пула без маршрута или DEX выключена (dex.pool_enabled).
    Off,
    /// Глубина не считается: нет курса встречной монеты к расчётной или вид пула без расчёта.
    NoDepth,
    /// Пул рынка: рынок ещё не посчитал его глубину на этом состоянии.
    Market,
    /// Обе стороны мельче dex.min_pool_liquidity_usd в полосе dex.depth_band_pct и сумма пробы не проходит.
    Shallow,
}

const NAMES: [&str; 7] = [
    "good",
    "invalid",
    "asleep",
    "off",
    "no_depth",
    "market_wait",
    "shallow",
];

/// Пулов по причинам (порядок — Why).
pub type Counts = [u32; NAMES.len()];

static LAST: LazyLock<Mutex<HashMap<String, Counts>>> = LazyLock::new(Default::default);

/// Допуск до расчёта глубины; None — считать глубину. Ошибок нет.
pub fn gate(ctx: &Ctx, e: &Entry) -> Option<Why> {
    if !e.valid {
        Some(Why::Invalid)
    } else if e.asleep {
        Some(Why::Asleep)
    } else if !e.family.graphable || super::dex_off::off(ctx, e.family.id) {
        Some(Why::Off)
    } else {
        None
    }
}

/// Счёт собранного графа вселенной; у рынка — ничего. Ошибок нет.
pub fn note(ctx: &Ctx, counts: Counts) {
    if ctx.universe {
        let mut m = LAST.lock().unwrap_or_else(|p| p.into_inner());
        m.insert(ctx.place.id.to_string(), counts);
    }
}

/// Для итога прохода: пулов по причинам, рёбер графа и сколько из них висячие — у монеты больше нет пулов, круга через неё
/// не бывает. Нет счёта (граф строит не фоновый владелец) — только рёбра. Ошибок нет.
pub fn last(ctx: &Ctx, g: &Graph) -> Value {
    let mut degree: FastMap<Address, u32> = FastMap::default();
    for i in 0..g.len() {
        let e = g.edge(i);
        *degree.entry(e.a).or_default() += 1;
        *degree.entry(e.b).or_default() += 1;
    }
    let single = |i: &usize| {
        let e = g.edge(*i);
        degree[&e.a] == 1 || degree[&e.b] == 1
    };
    let lonely = (0..g.len()).filter(single).count();
    let mut out = json!({"edges": g.len(), "coins": degree.len(), "lonely": lonely});
    let m = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if let (Some(c), Some(d)) = (m.get(ctx.place.id), out.as_object_mut()) {
        for (n, v) in NAMES.iter().zip(c) {
            d.insert((*n).into(), json!(v));
        }
    }
    out
}
