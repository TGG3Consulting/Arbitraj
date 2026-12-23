//! Решение 586 — экран «Разрешения»: монеты сделок бота для списка (api/allowances.rs uses) из записанной сделки
//! tests/data/restart_filled_2026-12-04/deal_DOS.json (кошелёк w2, покупка на MEXC, продажа на bsc_dex через пул
//! pancakeswap-v3-bsc 0xcbea…fa59): монета, DEX и пул маршрута, время последней сделки; чужой кошелёк — пусто.
use arb::api::allowances::uses;
use arb::core::deal::Deal;
use alloy_primitives::Address;
use arb::core::types::VenueId;
use chrono::{DateTime, Utc};

fn deal() -> Deal {
    let raw = std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    v["plan_profit_usd"] = serde_json::json!("0");
    serde_json::from_value(v).unwrap()
}

#[test]
fn recorded_deal_gives_coin_dex_pool_and_time() {
    let d = deal();
    let u = uses(std::slice::from_ref(&d), &VenueId("bsc_dex".into()), "w2");
    assert_eq!(u.len(), 1);
    assert_eq!(u[0].token, "0xb0f09ea9ae0515c3551080d4a745c8115aa30e37".parse::<Address>().unwrap());
    assert_eq!(u[0].ticker, "DOS");
    assert_eq!(u[0].dex, ["pancakeswap-v3-bsc"]);
    assert_eq!(u[0].pools, ["0xcbeaad783ffd2cea125e9d9b2ec21e639d20fa59".parse::<Address>().unwrap()]);
    let at: DateTime<Utc> = "2026-12-04T22:41:15.671993783Z".parse().unwrap();
    assert_eq!(u[0].last, Some(at));
    assert!(uses(&[d], &VenueId("bsc_dex".into()), "w1").is_empty(), "чужой кошелёк");
}
