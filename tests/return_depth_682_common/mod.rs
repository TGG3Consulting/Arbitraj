//! Файл: tests/return_depth_682_common/mod.rs
//! Что делает: общее для тестов решения 682 — записанные покупатели ATS (tests/data/return_depth_2026-12-25), соседняя сделка
//! на пути к площадке, её отметка времени, строки журнала. Площадка с газом и ловушками — pool.rs (проверка механизма).
//! Кто вызывает: tests/return_depth_*_682.rs. От чего зависит: arb::core, tests/deod_661_common.
#![allow(dead_code)]

pub mod pool;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::relay_part_target;
use arb::core::relay_value::Parts;
use arb::core::types::*;
use rust_decimal::Decimal;
use serde_json::Value;

use crate::deod_661_common::shop::Bids;
use crate::deod_661_common::*;

/// Комиссия вывода стенда: приход = количество − FEE.
pub const FEE: &str = "33";

/// Уровни снимка записи по времени получения.
pub fn recorded(at: &str) -> Bids {
    let text = include_str!("../data/return_depth_2026-12-25/mexc_bids.json");
    let all: Vec<Value> = serde_json::from_str(text).unwrap();
    let one = all.iter().find(|x| x["received_utc"] == at).unwrap();
    let rows: Vec<(String, String)> = serde_json::from_value(one["bids"].clone()).unwrap();
    rows.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect()
}

/// Сосед: `qty` монет едут с `from` на `to`. Время — на час вперёд: предел возраста тест проверяет отдельно.
pub fn rider(id: &str, from: &str, to: &str, qty: &str) -> Deal {
    let mut x = deal(id, qty, "100");
    x.at = v(from);
    x.step = Step::Transfer;
    x.transit_to = Some(v(to));
    x.updated_at = chrono::Utc::now() + chrono::Duration::hours(1);
    x
}

/// Кладёт сделку в учёт памяти (из ловушки площадки — без ожиданий).
pub fn put(core: &Core, x: Deal) {
    let mut deals = core.inner.deals.lock().unwrap();
    arb::core::unsettled::track(core, &x);
    deals.insert(x.id.clone(), x);
}

pub fn drop_deal(core: &Core, id: &str) {
    core.inner.deals.lock().unwrap().remove(id);
}

/// Наша сделка на bingx: на цель придёт ровно `n` монет.
pub fn ours(n: &str) -> Deal {
    let mut x = deal(REST, "1", "100");
    x.qty = d(n) + d(FEE);
    x
}

pub type Got = (Result<Parts, String>, Option<(Decimal, Decimal)>);

/// Оценка цели `to` для сделки — как её зовут автомат и кнопка.
pub async fn price(core: &Core, x: &Deal, to: &str, f_h: Option<Decimal>) -> Got {
    put(core, x.clone());
    relay_part_target::parts(core, x, &v(to), &asset(), None, f_h, &arb::core::relay_target::Leg::default()).await
}

/// Строки журнала, где есть `what`, от старых к новым.
pub async fn journal(core: &Core, what: &str) -> Vec<String> {
    let all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.into_iter().rev().map(|r| r.message).filter(|m| m.contains(what)).collect()
}
