//! Решение 586 — экран «Разрешения»: что api/allowances.rs берёт из учёта сделок, на записанной сделке
//! tests/data/restart_filled_2026-12-04/deal_DOS.json (кошелёк w2, покупка на MEXC, продажа на bsc_dex через пул
//! pancakeswap-v3-bsc 0xcbea…fa59): монеты для списка (uses) и незавершённые сделки для запрета отзыва (open) — та же
//! запись на каждом шаге сделки; сделка без счёта (до решения 132) — у кошелька переноса; чужой кошелёк — пусто.
use alloy_primitives::Address;
use arb::api::allowances::{open, uses};
use arb::core::deal::{Deal, Step};
use arb::core::types::VenueId;
use arb::gateway::allowances::OpenDeals;
use chrono::{DateTime, Utc};

fn deal() -> Deal {
    let raw = std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    v["plan_profit_usd"] = serde_json::json!("0");
    serde_json::from_value(v).unwrap()
}

fn dos() -> Address {
    "0xb0f09ea9ae0515c3551080d4a745c8115aa30e37".parse::<Address>().unwrap()
}

#[test]
fn recorded_deal_gives_coin_dex_pool_and_time() {
    let mut d = deal();
    let venue = VenueId("bsc_dex".into());
    let u = uses(std::slice::from_ref(&d), &venue, "w2", None);
    assert_eq!(u.len(), 1);
    assert_eq!(u[0].token, dos());
    assert_eq!(u[0].ticker, "DOS");
    assert_eq!(u[0].dex, ["pancakeswap-v3-bsc"]);
    assert_eq!(u[0].pools, ["0xcbeaad783ffd2cea125e9d9b2ec21e639d20fa59".parse::<Address>().unwrap()]);
    let at: DateTime<Utc> = "2026-12-04T22:41:15.671993783Z".parse().unwrap();
    assert_eq!(u[0].last, Some(at));
    assert!(uses(std::slice::from_ref(&d), &venue, "w1", Some("w1")).is_empty(), "чужой кошелёк");
    // Сделка до решения 132 — без счёта: она у кошелька переноса.
    d.dex_account = None;
    let old = std::slice::from_ref(&d);
    assert_eq!(uses(old, &venue, "w1", Some("w1")).len(), 1);
    assert!(uses(old, &venue, "w2", Some("w1")).is_empty());
    assert!(uses(old, &VenueId("eth_dex".into()), "w1", Some("w1")).is_empty(), "другая площадка");
}

#[test]
fn open_deal_holds_its_coin_and_trading_holds_everything() {
    let mut d = deal();
    let dex = VenueId("bsc_dex".into());
    let of = |d: &Deal, wallet: &str| open(std::slice::from_ref(d), &dex, wallet, None);
    assert_eq!(of(&d, "w2"), OpenDeals::default(), "закрытая сделка ничего не держит");
    let id = d.id.clone();
    for step in [Step::Transfer, Step::Stuck, Step::WaitingHuman, Step::Halted, Step::Buying, Step::Selling] {
        d.step = step;
        let o = of(&d, "w2");
        // Покупка у этой сделки — на MEXC, продажа — на bsc_dex (d.at).
        let trading = matches!(d.step, Step::Selling).then(|| id.clone());
        assert_eq!(o.trading, trading, "{:?}", d.step);
        assert!(o.coins.contains(&(dos(), id.clone())), "{:?}", d.step);
        assert_eq!(of(&d, "w1"), OpenDeals::default(), "чужой кошелёк");
    }
    d.step = Step::TakenOver;
    assert_eq!(of(&d, "w2"), OpenDeals::default(), "монеты забрал владелец");
}
