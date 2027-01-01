//! Файл: tests/multicur_wired_770.rs
//! Что проверяет: решение 770 — путь целиком, ядро → подписка → адаптер → поток → ядро, на настоящем адаптере BingX и записанных кадрах
//! LINK-USDT и LINK-USDC (tests/data/two_quotes_2026-12-29):
//! - список валют доходит до биржи: подписаны обе пары и пара обмена, стаканы обеих пар — в памяти ядра (критик П3.2, М6);
//! - биржа переименовала монету при том же адресе — стакан подписан под новым именем, и у биржи без списка (критик П3.2, О1);
//! - Phemex, каналов на два стакана: сделка началась после подписки — соединения те же и причина «нет места» прежняя, а при следующей
//!   пересподписке пара сделки место получает (критик П3.2, О4);
//! - Phemex при запуске: пары биржи ещё не известны, канал заняла вторая пара LINK, а SOL торгуется только к USDC — места исправлены одной
//!   новой подпиской (М5);
//! - валюту убрали из списка, возврат в ней кончился — её пары уходят одной новой подпиской, без постороннего толчка (критик П3.2, М2, М3).
//!
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_wired_common, arb::core.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;
mod multicur_registry_common;
mod multicur_wired_common;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::types::{Cash, Direction};
use arb::core::{Core, feed_hold, rebuild, unsettled};
use multicur_pairs_common::{BASE, listing, named, row, swap_row};
use multicur_registry_common::v;
use multicur_wired_common::{list, name, until, wired, wired_on};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Пары подписки, которую адаптер подтвердил ядру.
fn have(core: &Core) -> Vec<String> {
    have_on(core, "bingx")
}

fn have_on(core: &Core, venue: &str) -> Vec<String> {
    let subs = core.inner.subs.lock().unwrap();
    subs.have(&v(venue)).unwrap_or_default().iter().map(|p| p.to_string()).collect()
}

fn book(core: &Core, cash: Cash) -> bool {
    arb::core::ask::own_book(&core.inner.market.read().unwrap(), &v("bingx"), "LINK", &cash).is_some()
}

fn rows() -> Vec<Value> {
    vec![row("bingx", "LINK", "USDT"), row("bingx", "LINK", "USDC"), swap_row("bingx")]
}

#[tokio::test]
async fn list_reaches_exchange_and_books_come_back() {
    let (core, s) = wired("wired-list", "USDT", rows()).await;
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
    let (core, s) = wired("wired-rename", "USDT", vec![row("bingx", "LINK", "USDT"), new]).await;
    until("LINK", &s, || !s.sent_with("LINK-USDT").is_empty() && have(&core) == ["LINK"]).await;
    name(&core, "LINK9");
    until("LINK9", &s, || !s.sent_with("LINK9-USDT").is_empty() && have(&core) == ["LINK9"]).await;
}

#[tokio::test]
async fn end_of_return_drops_currency_at_once() {
    end_of_return("wired-return", true).await;
}

/// Направление — в основной валюте, продано в паре к USDC, часть возврата без подписи: конец возврата тоже отпускает валюту сам (М7).
#[tokio::test]
async fn end_of_unsigned_return_drops_currency_at_once() {
    end_of_return("wired-unsigned", false).await;
}

async fn end_of_return(test: &str, signed: bool) {
    let (core, s) = wired(test, "USDT", rows()).await;
    until("LINK без списка", &s, || have(&core) == ["LINK"] && !s.sent_with("LINK-USDT").is_empty()).await;
    list(&s, json!(["USDT", "USDC"])).await;
    until("обе пары", &s, || have(&core).contains(&"LINK/USDC".to_string()) && !s.sent_with("LINK-USDC").is_empty()).await;
    // Продано в паре к USDC, выручка возвращается; USDC из списка убрали.
    let asset = core.inner.coins.read().unwrap().live.iter().find(|c| c.asset.ticker == "LINK").unwrap().asset.clone();
    let dir = Direction { asset, buy_on: v("gate"), sell_on: v("bingx"), buy_cash: Cash::Base, sell_cash: if signed { named("USDC") } else { BASE } };
    let mut x = Deal::new("s1".into(), dir, Value::Null, Decimal::ONE);
    x.sells = vec![serde_json::from_value(json!({
        "request": {"venue": "bingx", "asset": x.direction.asset, "side": "Sell", "qty": "10", "worst_price": "1", "deal_id": "s1", "route": null, "cash": "USDC"},
        "status": "Filled", "filled_qty": "10", "avg_price": "30", "fees": [], "venue_ref": "1", "chain": null, "finished_at": "2026-12-29T00:00:00Z"
    })).unwrap()];
    (x.step, x.at) = (Step::Closed, v("bingx"));
    let (from, to, amount, cur) = (v("bingx"), v("gate"), Decimal::from(300), signed.then(|| "USDC".to_string()));
    x.usdt_return = Some(UsdtReturn::Retrying { amount, from: from.clone(), to: to.clone(), tries: 0, why: "сбой".into(), cur: cur.clone(), no: None });
    let keep = |x: &Deal| {
        core.inner.deals.lock().unwrap().insert(x.id.clone(), x.clone());
        unsettled::track(&core, x);
    };
    keep(&x);
    let subs = || s.sent.lock().unwrap().iter().filter(|(_, m)| m.contains("\"sub\"") && m.contains("LINK-USDT")).count();
    let before = subs();
    list(&s, json!(["USDT"])).await;
    rebuild::rebuild(&core).await;
    // У направления в основной валюте вторая пара монеты уходит сразу, вместе со списком.
    let held = before + usize::from(!signed);
    until("список без USDC", &s, || subs() == held && have(&core).contains(&"LINK/USDC".to_string()) == signed).await;
    feed_hold::on_saved(&core, &x);
    assert!(have(&core).iter().any(|p| p == "USDC" || p.ends_with("/USDC")), "возврат держит валюту: {:?}", have(&core));
    x.usdt_return = Some(UsdtReturn::Manual { amount, at: from, to, by: "тест".into(), credited: None, cur, no: None });
    keep(&x);
    feed_hold::on_saved(&core, &x);
    until("USDC отпущена", &s, || have(&core) == ["LINK"]).await;
    // Повторное сохранение законченной сделки подписку не поднимает; за всё время после смены списка подписка была одна.
    feed_hold::on_saved(&core, &x);
    rebuild::rebuild(&core).await;
    until("подписка ушла", &s, || subs() > held).await;
    assert_eq!((before, subs()), (2, held + 1), "без списка и со списком; после возврата — одна: {:?}", s.sent.lock().unwrap());
}

/// Перегон на bingx за USDC не состоялся: монета осталась на gate. Пару держал только он — подписка отпускает её сама, по записи сделки.
#[tokio::test]
async fn failed_relay_drops_its_pair_at_once() {
    let (core, s) = wired("wired-relay", "USDT", rows()).await;
    until("LINK без списка", &s, || have(&core) == ["LINK"]).await;
    list(&s, json!(["USDT", "USDC"])).await;
    until("обе пары", &s, || have(&core).contains(&"LINK/USDC".to_string())).await;
    let asset = core.inner.coins.read().unwrap().live.iter().find(|c| c.asset.ticker == "LINK").unwrap().asset.clone();
    let dir = Direction { asset, buy_on: v("gate"), sell_on: v("mexc"), buy_cash: BASE, sell_cash: BASE };
    let mut x = Deal::new("m1".into(), dir, Value::Null, Decimal::ONE);
    x.cash = Some(Box::new(serde_json::from_value(json!({"unit": "USDT", "buy": "USDT", "k": [], "sell": "USDT", "moved": ["bingx", "USDC"]})).unwrap()));
    (x.step, x.at, x.qty, x.transit_to) = (Step::Transfer, v("gate"), Decimal::TEN, Some(v("bingx")));
    let keep = |x: &Deal| {
        core.inner.deals.lock().unwrap().insert(x.id.clone(), x.clone());
        unsettled::track(&core, x);
    };
    keep(&x);
    list(&s, json!(["USDT"])).await;
    rebuild::rebuild(&core).await;
    until("список без USDC", &s, || have(&core).contains(&"LINK/USDC".to_string())).await;
    feed_hold::on_saved(&core, &x);
    assert!(have(&core).contains(&"LINK/USDC".to_string()), "монета едет: {:?}", have(&core));
    // Смена списка ещё будит пересборки: ждём, пока справочник секунду не меняется, — дальше пересобрать может только запись сделки.
    let live = || core.inner.coins.read().unwrap().live.clone();
    let quiet = async || {
        let (mut was, mut same) = (live(), 0);
        while same < 10 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            (was, same) = if std::sync::Arc::ptr_eq(&was, &live()) { (was, same + 1) } else { (live(), 0) };
        }
    };
    quiet().await;
    (x.step, x.transit_to) = (Step::Stuck, None);
    keep(&x);
    quiet().await;
    assert!(have(&core).contains(&"LINK/USDC".to_string()), "без записи сделки пару никто не отпускает: {:?}", have(&core));
    feed_hold::on_saved(&core, &x);
    until("USDC отпущена", &s, || have(&core) == ["LINK"]).await;
}

#[tokio::test]
async fn deal_pair_gets_seat_on_next_resubscribe() {
    let of = |t: &str, q: &str| row("phemex", t, q);
    let few = vec![of("LINK", "USDT"), of("LINK", "USDC"), swap_row("phemex")];
    let more = vec![("venue.ws_max_conns", json!(1)), ("venue.ws_symbols_per_conn", json!(2)), ("venue.symbols_refresh_s", json!(1))];
    let (core, s) = wired_on("phemex", "wired-seat", "USDT", few.clone(), more, &["LINK", "SOL"]).await;
    list(&s, json!(["USDT", "USDC"])).await;
    let cut = |t: &str, cash: Cash| core.inner.market.read().unwrap().no_channel(&v("phemex"), t, &cash).is_some();
    // Места: пара обмена, LINK к основной; вторая пара LINK — без канала.
    until("обе валюты", &s, || cut("LINK", named("USDC")) && !cut("LINK", BASE) && have_on(&core, "phemex").contains(&"LINK/USDC".to_string())).await;
    let conns = || s.sent.lock().unwrap().iter().map(|(n, _)| *n).max().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let before = conns();
    // Началась сделка в паре LINK/USDC: порядок ядра новый, а подписка — та же.
    let asset = core.inner.coins.read().unwrap().live.iter().find(|c| c.asset.ticker == "LINK").unwrap().asset.clone();
    let dir = Direction { asset, buy_on: v("gate"), sell_on: v("phemex"), buy_cash: BASE, sell_cash: named("USDC") };
    let x = Deal::new("s1".into(), dir, Value::Null, Decimal::ONE);
    core.inner.deals.lock().unwrap().insert(x.id.clone(), x.clone());
    unsettled::track(&core, &x);
    rebuild::rebuild(&core).await;
    let at = |p: &str| have_on(&core, "phemex").iter().position(|x| x == p);
    assert!(at("LINK/USDC") < at("LINK"), "{:?}", have_on(&core, "phemex"));
    // Справочник пар перечитан дважды и не изменился.
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    assert_eq!(conns(), before, "соединения не пересоздаются");
    assert!(cut("LINK", named("USDC")) && !cut("LINK", BASE), "причина — о той подписке, что идёт");
    // Биржа открыла SOL: адаптер подписывается сам — по свежему порядку.
    listing(&s.e, "phemex", few.into_iter().chain([of("SOL", "USDT")]).collect());
    until("место у пары сделки", &s, || !s.sent_with("sLINKUSDC").is_empty() && !cut("LINK", named("USDC"))).await;
    assert!(cut("LINK", BASE) && cut("SOL", BASE));
}

#[tokio::test]
async fn first_seats_are_fixed_when_pairs_are_known() {
    let of = |t: &str, q: &str| row("phemex", t, q);
    let rows = vec![of("LINK", "USDT"), of("LINK", "USDC"), of("SOL", "USDC"), swap_row("phemex")];
    let more = vec![("venue.ws_max_conns", json!(1)), ("venue.ws_symbols_per_conn", json!(3)), ("venue.quote_list", json!(["USDT", "USDC"]))];
    let (core, s) = wired_on("phemex", "wired-first", "USDT", rows, more, &["LINK", "SOL"]).await;
    let cut = |t: &str| core.inner.market.read().unwrap().no_channel(&v("phemex"), t, &named("USDC")).is_some();
    until("место у SOL", &s, || !s.sent_with("sSOLUSDC").is_empty() && cut("LINK") && !cut("SOL")).await;
    // Дальше подписка стоит: справочник пар тот же.
    let conns = || s.sent.lock().unwrap().iter().map(|(n, _)| *n).max().unwrap();
    let before = conns();
    for _ in 0..3 {
        rebuild::rebuild(&core).await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(conns(), before);
}
