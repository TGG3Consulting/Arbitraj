//! Решение 586 — экран «Разрешения»: что api/allowances.rs берёт из учёта сделок, на записанной сделке
//! tests/data/restart_filled_2026-12-04/deal_DOS.json (кошелёк w2, покупка на MEXC, продажа на bsc_dex через пул
//! pancakeswap-v3-bsc 0xcbea…fa59): монеты для списка (uses) и незавершённые сделки для запрета отзыва (open) — та же
//! запись на каждом шаге сделки; сделка без счёта (до решения 132) — у кошелька переноса; чужой кошелёк — пусто.
use alloy_primitives::Address;
use arb::api::allowances::{Who, open, uses};
use arb::core::deal::{Deal, Step};
use arb::core::types::{ChainId, VenueId};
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

/// Кто спрашивает: кошелёк; строки маппинга и «бот продолжит сам» — как заданы. Сеть монеты без метки — BSC (bsc_dex).
fn ask(d: &Deal, venue: &str, wallet: &str, row: Option<&str>, resumes: bool) -> OpenDeals {
    let net = |c: Option<&ChainId>| c.map_or("bsc_dex", |c| if c.0 == "ethereum" { "eth_dex" } else { "" }) == venue;
    let who = Who { wallet, legacy: None, row: &|_: &VenueId| row.map(str::to_string), resumes: &|_: &str| resumes, net: &net };
    open(std::slice::from_ref(d), &VenueId(venue.into()), &who)
}

#[test]
fn deal_the_bot_drives_blocks_every_revoke_and_waiting_one_holds_only_its_coin() {
    let mut d = deal();
    let id = d.id.clone();
    // Покупка — на MEXC, продажа — на bsc_dex: бот сам дойдёт до продажи здесь с любого из этих шагов.
    let (own, human) = ([Step::Buying, Step::Transfer, Step::Selling, Step::Stuck], [Step::Halted, Step::WaitingHuman]);
    for step in own {
        d.step = step;
        let o = ask(&d, "bsc_dex", "w2", None, false);
        assert_eq!(o.auto.as_ref(), Some(&id), "{step:?}");
        assert!(o.coins.contains(&(dos(), id.clone())), "{step:?}");
        assert_eq!(ask(&d, "bsc_dex", "w1", None, false), OpenDeals::default(), "чужой кошелёк");
    }
    for step in human {
        d.step = step;
        let o = ask(&d, "bsc_dex", "w2", None, false);
        assert_eq!(o.auto, None, "{step:?}: ждёт только человека");
        assert!(o.coins.contains(&(dos(), id.clone())), "{step:?}");
        let o = ask(&d, "bsc_dex", "w2", None, true);
        assert_eq!(o.auto.as_ref(), Some(&id), "{step:?}: выясняется после перезапуска — бот продолжит сам");
    }
    for step in [Step::Closed, Step::TakenOver] {
        d.step = step;
        assert_eq!(ask(&d, "bsc_dex", "w2", None, true), OpenDeals::default(), "{step:?}");
    }
    // Другая площадка того же кошелька: монета BSC в Ethereum не продаётся ни на одном шаге, и застрявшая тоже.
    for step in own {
        d.step = step;
        assert_eq!(ask(&d, "eth_dex", "w2", None, false).auto, None, "{step:?}");
    }
    // Застрявшая на бирже монета сети Ethereum — перегон возможен туда, а не на BSC.
    let mut e = d.clone();
    e.step = Step::Stuck;
    e.at = VenueId("mexc".into());
    e.direction.sell_on = VenueId("bybit".into());
    e.direction.asset.chain = Some(ChainId("ethereum".into()));
    e.position_asset = None;
    assert_eq!(ask(&e, "eth_dex", "w2", None, false).auto.as_ref(), Some(&id));
    assert_eq!(ask(&e, "bsc_dex", "w2", None, false).auto, None);
    d.step = Step::Stuck;
    // Застрявшая сделка биржа ↔ биржа (счёта нет): перегон пойдёт на кошелёк строки этой биржи.
    d.dex_account = None;
    assert_eq!(ask(&d, "bsc_dex", "w1", Some("w1"), false).auto.as_ref(), Some(&id));
    assert_eq!(ask(&d, "bsc_dex", "w1", Some("w2"), false), OpenDeals::default());
}
