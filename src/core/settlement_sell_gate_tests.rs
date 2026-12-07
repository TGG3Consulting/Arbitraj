//! Файл: core/settlement_sell_gate_tests.rs
//! Что делает: проверки решения 506 (Тигран 07.12.2026, живая LINGO 20261207194356963LINGO): продажа круга Base
//! решается как BSC — свежая котировка и порог итог ≥ 0 (sell::profitable), без сравнения со снимком цены входа;
//! нет котировки — отметка settlement_stuck::FLAG сразу (обычная продажа монеты, без повторов).
//! Цифры LINGO — из живой хронологии: предел списания 50.695248 USDT, план +0.79, факт продажи +0.63.
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_cycle_gate.rs (sell_gate), sell.rs (profitable), settlement_close_tests.rs (core, dec),
//! test_core.rs (пустой реестр площадок — котировки нет).
use super::deal::Deal;
use super::settlement_close_tests::{core, dec};
use super::types::{Asset, Direction, VenueId};

fn lingo() -> Deal {
    let d = Direction {
        asset: Asset {
            chain: None,
            contract: None,
            ticker: "LINGO".into(),
        },
        buy_on: VenueId("gate".into()),
        sell_on: VenueId("base_dex".into()),
    };
    let mut deal = Deal::new(
        "20261207194356963LINGO".into(),
        d,
        serde_json::json!({}),
        dec("0.79"),
    );
    deal.at = VenueId("base_dex".into());
    deal.qty = dec("5521.52864");
    deal.invested = dec("50.695248");
    deal
}

/// Цена DEX ниже снимка входа, но итог > 0 (+0.63) — продаём (раньше: «вышел за подтверждённую … цену»); итог < 0 — нет.
#[test]
fn lingo_lower_price_still_profitable() {
    let deal = lingo();
    assert!(super::sell::profitable(&deal, dec("51.325248")));
    assert!(!super::sell::profitable(&deal, dec("50.6")));
}

/// Нет котировки (пустой реестр) — продажи круга нет, сделка отмечена сразу (как BSC NoQuote → застрявшая).
#[tokio::test]
async fn no_quote_marks_stuck_at_once() {
    let core = core().await;
    let mut deal = lingo();
    let r = super::settlement_cycle_gate::sell_gate(&core, &mut deal).await;
    assert!(r.unwrap_err().contains("нет котировки продажи"));
    assert!(deal.plan.get(super::settlement_stuck::FLAG).is_some());
}

/// Код: у продажи нет сравнения со снимком входа; проверка выгодности — до заявки продажи.
#[test]
fn sell_has_no_entry_snapshot_compare() {
    let code = |s: &str| {
        s.lines()
            .map(|l| l.split("//").next().unwrap_or_default())
            .flat_map(str::split_whitespace)
            .collect::<String>()
    };
    let req = code(include_str!("settlement_request.rs"));
    assert!(!req.contains("sell&&worst<limit"));
    assert!(req.contains("(!sell&&worst>limit)"));
    let fund = code(include_str!("settlement_cycle_fund.rs"));
    assert!(!fund.contains("sell_limit<p.sell_limit"));
    let cycle = code(include_str!("settlement_cycle.rs"));
    let gate = cycle
        .find("settlement_cycle_gate::sell_gate(core,deal)")
        .unwrap();
    let sell = cycle
        .find("settlement_request::request(core,&deal.id,p,Side::Sell,")
        .unwrap();
    assert!(gate < sell);
}
