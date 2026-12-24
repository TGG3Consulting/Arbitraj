//! Файл: tests/exit_tax_609.rs
//! Что делает: решение 609 — налог продажи, измеренный пробой, отличает скрытый налог от движения цены. Решение ядра — на
//! настоящем ядре и SQLite во временной папке (сам замер на записях узла — tests/exit_sale_614.rs, exit_route_614.rs): SMARS закрывается, монета без налога при движении цены 5 % — нет, без замера налога — как в 248; снятие отметок.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, arb::venues::bsc_dex::exec::exit_gap, tests/{buy_bound_common, exit_core_common}. Моков нет.

mod buy_bound_common;
mod exit_core_common;

use alloy_primitives::Address;
use arb::core::types::{Asset, CheckState, CoinCheck, ExitGap, ExitTax, TokenTaxes, VenueId};
use arb::core::{blacklist, exit_gap, exit_gap_open};
use arb::venues::bsc_dex::exec::exit_gap::model_tax;
use buy_bound_common::d;
use exit_core_common::start;
use rust_decimal::Decimal;

#[test]
fn legs_with_different_taxes_are_summed_by_input() {
    // Доли с разным налогом складываются по входу: 100 монет без налога и 100 с налогом 10 % — 5 %.
    let two = model_tax(&[(d("100"), d("0")), (d("90"), d("10"))]).unwrap();
    assert_eq!(two.round_dp(6), d("5"));
    assert_eq!(model_tax(&[(d("1"), d("100"))]), None);
}

fn coin(n: u8) -> Asset {
    Asset { ticker: format!("C{n}"), chain: None, contract: Some(Address::repeat_byte(n)) }
}

/// Замер продажи: модель, получено, модельный налог, измеренный налог.
fn gap(a: &Asset, model: Decimal, real: Decimal, t: Decimal, seen: Option<Decimal>) -> ExitGap {
    ExitGap {
        venue: VenueId("bsc_dex".into()),
        asset: a.clone(),
        deal_id: "д609".into(),
        model_usdt: model,
        real_usdt: real,
        model_tax_pct: t,
        tax: seen.map(|real_pct| ExitTax { model_pct: t, real_pct }),
    }
}

fn check(a: &Asset, sell_pct: Decimal) -> CoinCheck {
    let z = Decimal::ZERO;
    let taxes = CheckState::Known(TokenTaxes { buy_pct: z, sell_pct, transfer_pct: z });
    let (venue, asset) = (VenueId("bsc_dex".into()), a.clone());
    CoinCheck { venue, asset, taxes, source: "тест".into(), checked_at: None, wait: None }
}

#[tokio::test]
async fn only_a_tax_above_the_model_closes_the_coin() {
    let (core, s, j) = start("close").await;
    let note = |a: &Asset| blacklist::manual(&s, a, &[]).map(|n| n.unwrap());
    // SMARS: модельный налог бота 10.11 — 7.6687 %, продажа теряет 8.8266 % (замер — tests/exit_route_614.rs).
    let (t, x) = (d("7.6687"), d("8.8266"));
    let (model, real) = (d("100"), (d("100") - x) / (d("100") - t) * d("100"));
    let smars = coin(1);
    exit_gap::on_gap(&core, gap(&smars, model, real, t, Some(x))).await;
    let text = note(&smars).expect("настоящий налог — закрыта");
    assert!(text.starts_with("Авто (решение 609)") && text.contains("измерен 8.826"), "{text}");
    // Прежний налог проверки её не открывает и заметку не меняет; налог, сошедшийся с измеренным, — открывает.
    exit_gap_open::on_check(&core, &check(&smars, t)).await;
    assert_eq!(note(&smars).as_deref(), Some(text.as_str()));
    exit_gap_open::on_check(&core, &check(&smars, d("8.83"))).await;
    assert_eq!(note(&smars), None);
    // Налога нет, цена ушла на 5 % — не закрыта, числа в журнале.
    let plain = coin(2);
    exit_gap::on_gap(&core, gap(&plain, d("100"), d("95"), Decimal::ZERO, Some(Decimal::ZERO))).await;
    assert_eq!(note(&plain), None);
    j.flushed().await;
    let log = j.list(100, None).await.unwrap();
    let moved = "движение цены: модель 100 ";
    assert!(log.iter().any(|e| e.kind == "core.exit_gap" && e.message.contains(moved)));
}

/// Налог не измерен — как в 248, с пометкой; закрытую по 248 проверка с прежним налогом не открывает — пишет в заметку.
#[tokio::test]
async fn an_unmeasured_tax_keeps_decision_248() {
    let (core, s, _j) = start("old").await;
    let note = |a: &Asset| blacklist::manual(&s, a, &[]).map(|n| n.unwrap());
    let a = coin(3);
    exit_gap::on_gap(&core, gap(&a, d("100"), d("95"), Decimal::ZERO, None)).await;
    let first = note(&a).unwrap();
    assert!(first.starts_with("Авто (решение 248)") && first.contains("налог не измерен"), "{first}");
    for (t, shown) in [("0", "налог сейчас 0% — проверьте"), ("1.23", "налог сейчас 1.2% — проверьте")] {
        exit_gap_open::on_check(&core, &check(&a, d(t))).await;
        let now = note(&a).expect("сама не открывается");
        assert!(now.starts_with(&first) && now.ends_with(shown), "{now}");
        assert_eq!(exit_gap_open::hint(&now, d(t)), None, "та же заметка не переписывается");
    }
    exit_gap_open::on_check(&core, &check(&a, d("5"))).await;
    assert_eq!(note(&a), None, "налог сошёлся с замером — снята, как раньше");
}
