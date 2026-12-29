//! Файл: tests/multicur_wired_770.rs
//! Что проверяет: решение 770 — путь целиком, ядро → подписка → адаптер → поток → ядро, на настоящем адаптере BingX и записанных кадрах
//! LINK-USDT и LINK-USDC (tests/data/two_quotes_2026-12-29):
//! - список валют доходит до биржи: подписаны обе пары и пара обмена, стаканы обеих пар — в памяти ядра (критик П3.2, М6);
//! - биржа переименовала монету при том же адресе — стакан подписан под новым именем, и у биржи без списка (критик П3.2, О1);
//! - валюту убрали из списка, возврат в ней кончился — её пары уходят одной новой подпиской, без постороннего толчка (критик П3.2, М2, М3).
//!
//! Справочник сетей СОСТАВЛЕН: строки RWA записи BingX под именем LINK — в записи сетей LINK нет.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_pairs_common, tests/multicur_registry_common, arb::core.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;
mod multicur_registry_common;

use std::sync::Arc;
use std::time::Duration;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::deps::Deps;
use arb::core::types::{Cash, Direction};
use arb::core::{Core, feed_hold, rebuild, unsettled};
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::scope::Scope;
use multicur_pairs_common::{BASE, Shop, listing, live, named, row, swap_row};
use multicur_registry_common::{networks, v};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Ядро с настоящим BingX: монета LINK, справочник пар — `rows`.
async fn wired(test: &str, rows: Vec<Value>) -> (Core, Shop) {
    let s = live(test, "bingx").await;
    listing(&s.e, "bingx", rows);
    for (k, x) in [("venue.enabled", json!(true)), ("venue.bsc_network", json!("BEP20")), ("venue.symbols_stale_s", json!(3600))] {
        s.set(k, x).await;
    }
    let net = Scope::Venue("bsc_dex".into());
    s.e.settings.set("dex.net_currency", net, Some(json!("USDT")), "тест").await.unwrap();
    let gw = Registry::new();
    gw.register(s.x.clone()).await;
    let notifier = Notifier { http: reqwest::Client::new(), settings: s.e.settings.clone(), vault: s.e.vault.clone(), journal: s.e.journal.clone() };
    let core = Core::start(Deps {
        gw,
        settings: s.e.settings.clone(),
        journal: s.e.journal.clone(),
        notifier,
        db: s.e.db.clone(),
        changes: s.e.changes.clone(),
        buffer: 1024,
        data_dir: s.e.dir.clone(),
    })
    .await;
    name(&core, "LINK");
    (core, s)
}

/// Имя единственной монеты в справочнике сетей биржи; адрес прежний.
fn name(core: &Core, ticker: &str) {
    let mut rows = networks()[&v("bingx")].to_vec();
    rows.retain(|i| ["RWA", "USDT"].contains(&i.asset.ticker.as_str()));
    rows.iter_mut().filter(|i| i.asset.ticker == "RWA").for_each(|i| i.asset.ticker = ticker.into());
    core.inner.networks.write().unwrap().insert(v("bingx"), Arc::new(rows));
    core.request_rebuild();
}

async fn list(s: &Shop, all: Value) {
    s.set("venue.quote_list", all).await;
}

/// Ждёт условие. Принимает: что ждём — для текста.
async fn until(what: &str, s: &Shop, ok: impl Fn() -> bool) {
    for _ in 0..1000 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}; отправлено: {:?}", s.sent.lock().unwrap());
}

/// Пары подписки, которую адаптер подтвердил ядру.
fn have(core: &Core) -> Vec<String> {
    let subs = core.inner.subs.lock().unwrap();
    subs.have(&v("bingx")).unwrap_or_default().iter().map(|p| p.to_string()).collect()
}

fn book(core: &Core, cash: Cash) -> bool {
    arb::core::ask::own_book(&core.inner.market.read().unwrap(), &v("bingx"), "LINK", &cash).is_some()
}

fn rows() -> Vec<Value> {
    vec![row("bingx", "LINK", "USDT"), row("bingx", "LINK", "USDC"), swap_row("bingx")]
}

#[tokio::test]
async fn list_reaches_exchange_and_books_come_back() {
    let (core, s) = wired("wired-list", rows()).await;
    until("LINK без списка", &s, || have(&core) == ["LINK"] && book(&core, BASE)).await;
    assert!(s.sent_with("LINK-USDC").is_empty() && s.sent_with("USDC-USDT").is_empty());
    list(&s, json!(["USDT", "USDC"])).await;
    until("обе пары", &s, || have(&core).contains(&"LINK/USDC".to_string()) && book(&core, named("USDC"))).await;
    assert!(book(&core, BASE) && !s.sent_with("USDC-USDT").is_empty());
}

#[tokio::test]
async fn renamed_coin_is_subscribed_under_new_name() {
    let mut new = row("bingx", "LINK", "USDT");
    (new["symbol"], new["displayName"]) = (json!("LINK9-USDT"), json!("LINK9-USDT"));
    let (core, s) = wired("wired-rename", vec![row("bingx", "LINK", "USDT"), new]).await;
    until("LINK", &s, || !s.sent_with("LINK-USDT").is_empty() && have(&core) == ["LINK"]).await;
    name(&core, "LINK9");
    until("LINK9", &s, || !s.sent_with("LINK9-USDT").is_empty() && have(&core) == ["LINK9"]).await;
}

#[tokio::test]
async fn end_of_return_drops_currency_at_once() {
    let (core, s) = wired("wired-return", rows()).await;
    until("LINK без списка", &s, || have(&core) == ["LINK"]).await;
    list(&s, json!(["USDT", "USDC"])).await;
    until("обе пары", &s, || have(&core).contains(&"LINK/USDC".to_string()) && !s.sent_with("LINK-USDC").is_empty()).await;
    // Продано в паре к USDC, выручка возвращается; USDC из списка убрали.
    let asset = core.inner.coins.read().unwrap().live.iter().find(|c| c.asset.ticker == "LINK").unwrap().asset.clone();
    let dir = Direction { asset, buy_on: v("gate"), sell_on: v("bingx"), buy_cash: Cash::Base, sell_cash: named("USDC") };
    let mut x = Deal::new("s1".into(), dir, Value::Null, Decimal::ONE);
    (x.step, x.at) = (Step::Closed, v("bingx"));
    let (from, to, amount, cur) = (v("bingx"), v("gate"), Decimal::from(300), Some("USDC".to_string()));
    x.usdt_return = Some(UsdtReturn::Retrying { amount, from: from.clone(), to: to.clone(), tries: 0, why: "сбой".into(), cur: cur.clone(), no: None });
    let keep = |x: &Deal| {
        core.inner.deals.lock().unwrap().insert(x.id.clone(), x.clone());
        unsettled::track(&core, x);
    };
    keep(&x);
    let before = s.sent_with("LINK-USDT").len();
    list(&s, json!(["USDT"])).await;
    rebuild::rebuild(&core).await;
    feed_hold::on_saved(&core, &x);
    assert!(have(&core).contains(&"LINK/USDC".to_string()), "возврат держит валюту: {:?}", have(&core));
    x.usdt_return = Some(UsdtReturn::Manual { amount, at: from, to, by: "тест".into(), credited: None, cur, no: None });
    keep(&x);
    feed_hold::on_saved(&core, &x);
    until("USDC отпущена", &s, || have(&core) == ["LINK"]).await;
    // Повторное сохранение законченной сделки подписку не поднимает; за всё время после смены списка подписка была одна.
    feed_hold::on_saved(&core, &x);
    rebuild::rebuild(&core).await;
    until("подписка ушла", &s, || s.sent_with("LINK-USDT").len() > before).await;
    let again = s.sent.lock().unwrap()[..].iter().filter(|(_, m)| m.contains("\"sub\"") && m.contains("LINK-USDT")).count();
    assert_eq!(again, 3, "без списка, со списком, после возврата: {:?}", s.sent.lock().unwrap());
}
