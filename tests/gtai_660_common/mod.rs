//! Файл: tests/gtai_660_common/mod.rs
//! Что делает: решение 660 — записанный случай GTAI на Gate 24.12.2026 (tests/data/gtai_gate_2026-12-24/journal.json):
//! числа по пути JSON и три сделки инцидента (С1, С2, С3) на заданной бирже в нужном состоянии: зачислена и ждёт доли,
//! ещё в пути, доля решена по раннему снимку (как было у живого бота).
//! Кто вызывает: tests/credit_queue_660_gtai.rs, tests/credit_recover_660.rs, tests/credit_recover_human_660.rs,
//! tests/credit_pair_660.rs.
//! От чего зависит: arb::core; serde_json, rust_decimal.

#![allow(dead_code)]

use arb::core::credit_fact::{Basis, CreditFact, confirm, set_rest};
use arb::core::deal::{Deal, Step};
use arb::core::types::{Asset, Direction, VenueId};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Записанный журнал.
pub fn journal() -> Value {
    let p = "/tests/data/gtai_gate_2026-12-24/journal.json";
    let t = std::fs::read_to_string(format!("{}{p}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    serde_json::from_str(&t).unwrap()
}

/// Число журнала по пути JSON Pointer.
pub fn n(ptr: &str) -> Decimal {
    let v = journal();
    v.pointer(ptr)
        .and_then(Value::as_str)
        .unwrap()
        .parse()
        .unwrap()
}

/// Сделка инцидента номер `i` (0 — С1, 1 — С2, 2 — С3) DEX → `venue`, монета `ticker`: зачислена, ждёт доли, шаг
/// «продажа»; запись, снимок посторонних (только у С1) и время зачисления — из журнала.
pub fn deal(i: usize, venue: &str, ticker: &str) -> Deal {
    let v = journal();
    let x = &v["deals"][i];
    let at = x["credited_at"].as_str().unwrap().parse().unwrap();
    let record = n(&format!("/deals/{i}/record"));
    let id = x["id"].as_str().unwrap();
    // Снимок посторонних — только у первой (README данных): вторую и третью выводили при сделке в пути.
    let snap = v["outsider_of"].as_str() == Some(id);
    let dir = Direction {
        asset: Asset {
            chain: None,
            ticker: ticker.into(),
            contract: None,
        },
        buy_on: VenueId("bsc_dex".into()),
        sell_on: VenueId(venue.into()),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    let mut d = Deal::new(id.into(), dir, json!({}), Decimal::ZERO);
    d.step = Step::Selling;
    d.at = VenueId(venue.into());
    d.qty = record;
    d.credit = Some(Box::new(CreditFact {
        venue: VenueId(venue.into()),
        record,
        outsider: snap.then(|| n("/outsider")),
        outsider_at: snap.then_some(at),
        share: None,
        basis: None,
        at,
        rest: None,
        reread: None,
    }));
    d
}

/// Та же сделка ещё в пути: монеты на DEX, получатель — биржа.
pub fn coming(i: usize, venue: &str, ticker: &str) -> Deal {
    let mut d = deal(i, venue, ticker);
    d.credit = None;
    d.step = Step::Transfer;
    d.at = VenueId("bsc_dex".into());
    d.transit_to = Some(VenueId(venue.into()));
    d
}

/// Та же сделка после решения живого бота по раннему снимку: доля из журнала, остаток — запись минус доля. У С2 доля
/// продана (374), хвост — пыль, количество 0. С1 (доля 0) остаётся ждущей.
pub fn decided_early(i: usize, venue: &str, ticker: &str) -> Deal {
    let mut d = deal(i, venue, ticker);
    let (record, share) = (d.qty, n(&format!("/deals/{i}/share_was")));
    if share.is_zero() {
        return d;
    }
    confirm(&mut d, share, Basis::Balance);
    set_rest(&mut d, record - share);
    if i == 1 {
        d.dust = share - n("/deals/1/sold");
        d.qty = Decimal::ZERO;
    }
    d
}
