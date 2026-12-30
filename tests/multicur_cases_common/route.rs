//! Файл: tests/multicur_cases_common/route.rs
//! Что делает: решение 770 — маршрут возврата словами. Отдельно от стенда: стендом снимаются и снимки прежней сборки, где маршрутов нет.
//! Кто вызывает: tests/multicur_cases_770.rs, tests/multicur_route_770.rs. От чего зависит: arb::core::cash_route.
#![allow(dead_code)]

use arb::core::cash_route::{Route, Swap};
use arb::core::dirctx::DirCtx;

/// Маршрут словами: «обмен до | валюта возврата | обмен после».
pub fn told(r: &Route) -> String {
    let step = |x: &Option<Swap>| x.as_ref().map_or("—".into(), |x| format!("{}→{} на {}", x.give, x.take, x.at.0));
    format!("{} | {} | {}", step(&r.before), r.asset.ticker, step(&r.after))
}

/// Валюты продажи на DEX, которые считаются после подбора, и их маршруты.
pub fn other(cx: &DirCtx) -> Vec<Vec<String>> {
    cx.cash.iter().flat_map(|r| &r.other).map(|g| g.iter().map(told).collect()).collect()
}

/// Маршруты контекста словами.
pub fn routes(cx: &DirCtx) -> Vec<String> {
    cx.cash.iter().flat_map(|r| &r.all).map(told).collect()
}
