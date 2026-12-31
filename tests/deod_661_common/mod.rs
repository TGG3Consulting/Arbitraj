//! Файл: tests/deod_661_common/mod.rs
//! Что делает: стенд решения 661 — живое ядро (SQLite во временной папке) и три площадки контракта шлюза (shop.rs):
//! bingx, где лежит монета (стаканы — запись 23.12.2026, tests/data/deod_2026-12-23), bsc_dex — площадка покупки и
//! poloniex — ещё одна цель перегона (их цены задаёт тест). Настройки «Перегона» — как у владельца 23.12 (режим relay,
//! один перегон, порог 20 %). СОСТАВЛЕНО ПО ФОРМАТУ: ответы на ордера, баланс, правила пары (шаг 0,01, минимум 1 USDT),
//! суммы сделки (вложено 960, затраты 18), адрес контракта — условный; комиссия вывода 33 и минимум 304,56 DEOD — из
//! журнала бота 23.12. Перевод на стенде не исполняется: вывод отклоняется.
//! Решение 751: площадка показывает первые строки стакана и отдаёт остальные отдельным запросом (deep.rs).
//! Кто вызывает: tests/sell_split_*_661.rs, tests/deep_stream_751.rs, tests/deep_sale_751.rs.
//! От чего зависит: arb::core, arb::gateway, arb::venues::bingx (разбор отказов), arb::settings, arb::storage.
#![allow(dead_code, unused_imports)]

mod deals;
pub mod deep;
pub mod shop;
mod stand;
mod start;
mod venue;

use arb::core::types::*;
use arb::gateway::errors::GatewayError;
use arb::gateway::events::SpotPairState;
use arb::venues::bingx::errors::{Op, from_code};
use rust_decimal::Decimal;
use serde_json::Value;
use shop::Bids;

pub use deals::*;
pub use stand::Stand;
pub use start::*;

pub const COIN: &str = "DEOD";
pub const Q: &str = "113561.86";
/// Стек потока теста (как tests/core_market_sell_268.rs). Параметр теста, не настройка бота.
const STACK: usize = 16 * 1024 * 1024;
const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/deod_2026-12-23");

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

pub fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

pub fn asset() -> Asset {
    Asset {
        ticker: COIN.into(),
        chain: None,
        contract: Some(alloy_primitives::Address::repeat_byte(0x66)),
    }
}

/// Все кадры записи: (номер, мс от 15:38:00, покупатели).
pub fn frames() -> Vec<(u64, i64, Bids)> {
    let text = std::fs::read_to_string(format!("{DATA}/bingx_bids.jsonl")).unwrap();
    text.lines()
        .map(|l| {
            let x: Value = serde_json::from_str(l).unwrap();
            let rows: Vec<(String, String)> = serde_json::from_value(x["bids"].clone()).unwrap();
            let bids = rows.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect();
            (x["i"].as_u64().unwrap(), x["ms"].as_i64().unwrap(), bids)
        })
        .collect()
}

/// Кадры записи, которые в журнале и разборе случая стоят под номерами №21, №67 и №75 (те же уровни).
pub const N21: u64 = 7;
pub const N67: u64 = 66;
pub const N75: u64 = 76;

/// Кадр записи по номеру.
pub fn frame(i: u64) -> Bids {
    frames().into_iter().find(|f| f.0 == i).unwrap().2
}

/// Один уровень: цена и количество заданы тестом.
pub fn level(price: &str, qty: &str) -> Bids {
    vec![PriceLevel { price: d(price), qty: d(qty) }]
}

/// Записанный отказ BingX через разбор адаптера; у рыночного код коридора снят, как у адаптера (market_sell.rs).
pub fn refusal(name: &str, market: bool) -> GatewayError {
    let text = std::fs::read_to_string(format!("{DATA}/errors.json")).unwrap();
    let all: Value = serde_json::from_str(&text).unwrap();
    let e = &all[name];
    let msg = e["msg"].as_str().unwrap();
    let e = from_code(e["code"].as_i64().unwrap(), msg, Op::Trade, "");
    if market { e.no_price_range() } else { e }
}

/// Правила пары стенда (max — предел суммы ордера).
pub fn pair(max: Option<&str>) -> SpotPairState {
    SpotPairState {
        ticker: COIN.into(),
        status: 1,
        online: true,
        api_buy: true,
        api_sell: true,
        step_size: d("0.01"),
        min_notional: Some(Decimal::ONE),
        max_notional: max.map(d),
        min_qty: None,
        max_qty: None,
        order_block: None,
        price_band: None,
        cash: arb::core::types::Cash::Base,
    }
}

/// Тело теста в потоке со стеком STACK на своём рантайме; дольше 60 с — ошибка (круг продажи обязан кончаться).
pub fn big<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let run = move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(60), body).await })
            .expect("продажа не закончилась");
    };
    std::thread::Builder::new().stack_size(STACK).spawn(run).unwrap().join().unwrap();
}
