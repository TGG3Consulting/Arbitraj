//! Файл: tests/multicur_subscribe_770.rs
//! Что проверяет: решение 770, П3.2 — подписка биржи парами (core/subscribe_pairs.rs, проект, 9.1, 9.4):
//! - порядок мест: пары обмена → пары идущих сделок в любой валюте → основная валюта → остальные; одна валюта — прежний список;
//! - набор валют — в каждой подписке; убранная из списка валюта держится, пока ею идёт сделка или возврат, — в подписке, в справочнике и в
//!   деньгах биржи, а новых направлений в ней нет (критик П3.1, О1); держит и часть возврата без подписи, и ожидание группы (П3.2, О3);
//! - смена порядка и добавление валюты подписку не сбрасывают, стаканы на месте; CoinEx вторую пару не получает;
//! - DEX: прежние монеты первыми, монеты ради второй валюты — после них.
//!
//! Ядро — tests/multicur_registry_common/live.rs; настоящие адаптеры на той же подписке — multicur_channels_770.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::core.
mod multicur_registry_common;

use arb::core::Core;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::quotes::{is_money, known};
use arb::core::registry::CoinEntry;
use arb::core::subscribe::wanted;
use arb::core::types::{Asset, Cash, Direction, VenueId};
use arb::core::dirctx::DirCtx;
use arb::core::{feed_hold, quote_switch, rebuild, unsettled, venue_ticker};
use arb::gateway::contract::VenueKind;
use arb::settings::live::Change;
use arb::settings::scope::Scope;
use multicur_registry_common::live::{COIN, core, kinds, list, pairs};
use multicur_registry_common::{book_event, pool_event, token, usdt, v};
use rust_decimal::Decimal;
use serde_json::{Value, json};

fn named(t: &str) -> Cash {
    Cash::Named(t.into())
}

/// Подписка биржи именами пар и набор валют.
fn sub(core: &Core, venue: &str) -> (Vec<String>, Vec<String>) {
    let (pairs, loaded) = wanted(core, &v(venue), VenueKind::Cex);
    (pairs.iter().map(|p| p.to_string()).collect(), loaded)
}

fn coin(core: &Core, ticker: &str) -> CoinEntry {
    let book = core.inner.coins.read().unwrap().clone();
    book.live.iter().find(|c| c.asset.ticker == ticker).unwrap().clone()
}

/// Идущая сделка: куплено на gate, продажа на bingx в паре к `cash`.
fn deal(core: &Core, id: &str, ticker: &str, cash: Cash) -> Deal {
    let dir = Direction { asset: coin(core, ticker).asset, buy_on: v("gate"), sell_on: v("bingx"), buy_cash: Cash::Base, sell_cash: cash };
    let mut x = Deal::new(id.into(), dir, Value::Null, Decimal::ONE);
    x.at = v("bingx");
    x.qty = Decimal::from(10);
    x
}

fn keep(core: &Core, x: &Deal) {
    core.inner.deals.lock().unwrap().insert(x.id.clone(), x.clone());
    unsettled::track(core, x);
}

/// Закрытая сделка: монеты проданы, выручка возвращается с bingx на gate.
fn closed(core: &Core, cash: Cash, cur: Option<&str>, done: bool) -> Deal {
    let mut x = deal(core, "s1", COIN, cash);
    x.step = Step::Closed;
    x.qty = Decimal::ZERO;
    x.usdt_return = Some(part(cur, done));
    x
}

fn part(cur: Option<&str>, done: bool) -> UsdtReturn {
    let (from, to, cur, amount) = (v("bingx"), v("gate"), cur.map(str::to_string), Decimal::from(300));
    if done {
        UsdtReturn::Manual { amount, at: from, to, by: "тест".into(), credited: None, cur, no: None }
    } else {
        UsdtReturn::Retrying { amount, from, to, tries: 0, why: "сбой".into(), cur, no: None }
    }
}

#[tokio::test]
async fn single_currency_same_list() {
    let core = core("sub-one").await;
    rebuild::rebuild(&core).await;
    let (pairs, loaded) = sub(&core, "bingx");
    let mut sorted = pairs.clone();
    sorted.sort();
    assert_eq!((pairs.clone(), loaded), (sorted, vec![]), "прежний порядок, набор пуст");
    assert!(pairs.len() > 10 && !pairs.iter().any(|p| p.contains('/')));
    // Список из одной основной валюты — те же монеты в том же порядке.
    list(&core, "bingx", Some(json!(["USDT"]))).await;
    rebuild::rebuild(&core).await;
    assert_eq!(sub(&core, "bingx"), (pairs, vec![]));
}

#[tokio::test]
async fn order_is_swap_deals_base_rest() {
    let core = core("sub-order").await;
    rebuild::rebuild(&core).await;
    let (one, _) = sub(&core, "bingx");
    list(&core, "bingx", Some(json!(["USDT", "USDC"]))).await;
    rebuild::rebuild(&core).await;
    keep(&core, &deal(&core, "s1", "XPIN", named("USDC")));
    let (all, loaded) = sub(&core, "bingx");
    assert_eq!(loaded, ["USDC"]);
    assert_eq!(all[..3], ["USDC", "USDT/USDC", "XPIN/USDC"], "обе стороны пары обмена, затем пара сделки");
    let base: Vec<String> = one.iter().filter(|p| *p != "USDC").cloned().collect();
    assert_eq!(all[3..3 + base.len()], base[..], "основная валюта — прежний порядок");
    let rest = &all[3 + base.len()..];
    assert_eq!(rest.len(), one.len() - 1, "у каждой монеты, кроме сделки, вторая пара");
    assert!(rest.iter().all(|p| p.ends_with("/USDC")));
    assert_eq!(rest.last().unwrap(), "RWA/USDC", "у RWA есть пара к основной — её вторая пара последняя");
}

#[tokio::test]
async fn two_pairs_of_one_coin() {
    let core = core("sub-two").await;
    list(&core, "bingx", Some(json!(["USDT", "USDC", "ZUSD"]))).await;
    rebuild::rebuild(&core).await;
    let (all, loaded) = sub(&core, "bingx");
    assert_eq!(loaded, ["USDC", "ZUSD"]);
    for p in ["RWA", "RWA/USDC", "RWA/ZUSD", "USDC", "ZUSD", "ZUSD/USDC", "USDC/ZUSD"] {
        assert_eq!(all.iter().filter(|x| *x == p).count(), 1, "{p}");
    }
}

/// Мера K и валюта списка: USDT в наборе, даже если в списке её нет.
#[tokio::test]
async fn known_includes_usdt() {
    let core = core("sub-usdt").await;
    let gate = Scope::Venue("gate".into());
    core.inner.deps.settings.set("venue.quote_asset", gate, Some(json!("USDC")), "тест").await.unwrap();
    list(&core, "gate", Some(json!(["USDC", "FDUSD"]))).await;
    rebuild::rebuild(&core).await;
    assert_eq!(known(&core, &v("gate")), ["USDC", "FDUSD", "USDT"]);
    let (all, loaded) = sub(&core, "gate");
    assert_eq!(loaded, ["FDUSD", "USDT"]);
    assert!(["USDC/USDT", "FDUSD/USDT", "USDT"].iter().all(|p| all[..6].contains(&p.to_string())), "{:?}", &all[..6]);
    assert!(!all.iter().any(|p| p == "RWA/USDT"), "монеты к USDT не подписываются: её нет в списке");
}

/// USDC убрали из списка, а сделка в паре к ней идёт: поток, справочник и деньги её держат, новых направлений нет; потом держит подписанный
/// возврат; кончился — валюты нет нигде.
#[tokio::test]
async fn removed_currency_held_by_deal() {
    let core = core("sub-held").await;
    list(&core, "bingx", Some(json!(["USDT", "USDC"]))).await;
    rebuild::rebuild(&core).await;
    let mut x = deal(&core, "s1", COIN, named("USDC"));
    keep(&core, &x);
    let named_dirs = |c: &CoinEntry| c.directions().iter().filter(|d| !d.sell_cash.is_base() || !d.buy_cash.is_base()).count();
    assert_eq!(named_dirs(&coin(&core, COIN)), 2);
    for left in [Some(json!(["USDT"])), None] {
        list(&core, "bingx", left).await;
        rebuild::rebuild(&core).await;
        let (all, loaded) = sub(&core, "bingx");
        assert_eq!((all[..3].to_vec(), loaded), (vec!["USDC".to_string(), "USDT/USDC".into(), "RWA/USDC".into()], vec!["USDC".to_string()]));
        assert_eq!(all.iter().filter(|p| p.ends_with("/USDC")).count(), 2, "вторые пары остальных монет сняты");
        assert_eq!(named_dirs(&coin(&core, COIN)), 0);
        assert!(is_money(&core, &v("bingx"), "USDC") && !is_money(&core, &v("gate"), "USDC"));
        // Биржа ведёт пару сделки: контекст идущей сделки доходит до дальнейших проверок, новый — нет.
        let c = coin(&core, COIN);
        let p = c.presence.iter().find(|p| p.venue.0 == "bingx").unwrap();
        assert!(p.serves(&named("USDC")) && !p.is_open(&named("USDC")));
        let e = DirCtx::build_held(&core, &x).err().unwrap_or_default();
        assert!(!e.contains("нет у монеты"), "{e}");
        assert_eq!(DirCtx::build(&core, &x.direction).err().as_deref(), Some("B нет у монеты"));
    }
    // Биржу выключили — держится то же.
    let ((all, loaded), held) = feed_hold::want_disabled(&core, &v("bingx"));
    assert!(held && loaded == ["USDC"] && all.iter().any(|p| p.to_string() == "RWA/USDC"));
    // Продано, USDC возвращается: держится то же — список меняется один раз, когда валюта отпущена (критик П3.2, М2).
    x.step = Step::Closed;
    x.qty = Decimal::ZERO;
    let before = sub(&core, "bingx");
    x.usdt_return = Some(part(Some("USDC"), false));
    keep(&core, &x);
    rebuild::rebuild(&core).await;
    assert_eq!(sub(&core, "bingx"), before);
    let ((all, _), held) = feed_hold::want_disabled(&core, &v("bingx"));
    assert!(held && all.len() == 3, "{all:?}");
    x.usdt_return = Some(part(Some("USDC"), true));
    keep(&core, &x);
    rebuild::rebuild(&core).await;
    let (all, loaded) = sub(&core, "bingx");
    assert!(loaded.is_empty() && !all.iter().any(|p| p.contains('/')) && !is_money(&core, &v("bingx"), "USDC"));
    assert!(!feed_hold::want_disabled(&core, &v("bingx")).1);
}

/// Сделка продаёт за USDT, а USDC у неё — уже полученная выручка или валюта маршрута возврата: убранную из списка, её держат сама валюта и пара обмена, и ни одной пары монеты
/// или нового направления от этого нет. Возврат прямой или выключен, снимка нет — не держит ничего. Сделка с возвратом кончилась — отпущена.
#[tokio::test]
async fn revenue_and_route_hold_only_the_currency() {
    use arb::core::proceeds_ledger::CashPart;
    let core = core("sub-route").await;
    rebuild::rebuild(&core).await;
    let money = |p: &&String| ["USDT", "USDC", "ZUSD"].contains(&p.split('/').next().unwrap());
    let coins = sub(&core, "bingx").0.iter().filter(|p| !money(p)).count();
    for id in ["bingx", "gate"] {
        list(&core, id, Some(json!(["USDT", "USDC", "ZUSD"]))).await;
    }
    rebuild::rebuild(&core).await;
    let snapshot = |goes: &str| {
        let swap = |at: &str, give: &str, take: &str| json!({ "at": at, "give": give, "take": take, "base": "USDC", "buy": false });
        let back = json!({ "cur": "USDC", "asset": { "chain": null, "ticker": "USDC", "contract": "0x00000000000000000000000000000000000077a1" }, "net": "BSC", "before": swap("bingx", "ZUSD", "USDC"), "after": swap("gate", "USDC", "USDT") });
        serde_json::from_value(json!({ "unit": "USDT", "buy": "USDT", "k": [], "sell": "USDT", "goes": goes, "back": back })).unwrap()
    };
    let revenue = || vec![CashPart { venue: v("bingx"), quote: "USDC".into(), raw: Decimal::from(40), ledger: Decimal::from(40), unpriced: Decimal::ZERO, gone: Decimal::ZERO }];
    for id in ["bingx", "gate"] {
        list(&core, id, Some(json!(["USDT"]))).await;
    }
    let held = |at: &str| feed_hold::currencies(&core, &v(at));
    let named_dirs = |c: &CoinEntry| c.directions().iter().filter(|d| !d.sell_cash.is_base() || !d.buy_cash.is_base()).count();
    for (what, goes, sold, at_sale, at_home) in [
        ("маршрут", Some("Route"), false, vec!["USDC", "ZUSD"], vec!["USDC"]),
        ("выручка", Some("Straight"), true, vec!["USDC"], vec!["USDC"]),
        ("прямой возврат", Some("Straight"), false, vec![], vec![]),
        ("возврат выключен", Some("Off"), false, vec![], vec![]),
        ("снимка нет", None, true, vec![], vec![]),
    ] {
        let mut x = deal(&core, "s1", COIN, Cash::Base);
        x.cash = goes.map(|g| Box::new(snapshot(g)));
        if sold {
            x.cash_parts = revenue();
        }
        keep(&core, &x);
        rebuild::rebuild(&core).await;
        assert_eq!((held("bingx"), held("gate")), (at_sale.iter().map(|x| x.to_string()).collect(), at_home.iter().map(|x| x.to_string()).collect()), "{what}");
        let (all, loaded) = sub(&core, "bingx");
        assert_eq!(all.iter().filter(|p| p.contains('/') && !money(p)).count(), 0, "{what}: вторых пар монет нет: {all:?}");
        assert_eq!(all.iter().filter(|p| !money(p)).count(), coins, "{what}: монет столько же");
        assert_eq!((loaded.is_empty(), named_dirs(&coin(&core, COIN))), (at_sale.is_empty(), 0), "{what}");
        // Кончилась: выручка дома.
        (x.step, x.qty) = (Step::Closed, Decimal::ZERO);
        x.usdt_return = Some(part(Some("USDC"), true));
        keep(&core, &x);
        assert_eq!((held("bingx").len(), held("gate").len()), (0, 0), "{what}: отпущена");
    }
}

/// Критик П3.2, О3: списка нет, а выручка в USDC ещё лежит на бирже — часть «не вернулись» без подписи валюты и ожидание общего возврата группы.
/// Валюту даёт пара сделки, а если продано в другой паре — продажи.
#[tokio::test]
async fn unsigned_and_waiting_money_is_held() {
    let core = core("sub-owed").await;
    rebuild::rebuild(&core).await;
    let held = |x: &Deal| {
        keep(&core, x);
        feed_hold::currencies(&core, &v("bingx"))
    };
    let usdc = || named("USDC");
    let mut x = closed(&core, usdc(), None, false);
    x.usdt_return = Some(UsdtReturn::NotReturned { result_at_failure: None, amount: Decimal::from(300), at: v("bingx"), why: "валюта неясна".into(), maybe_sent: None, cur: None, no: None });
    assert_eq!(held(&x), ["USDC"], "пара направления");
    assert!(is_money(&core, &v("bingx"), "USDC"));
    // Направление — в основной валюте, продано в паре к USDC.
    let mut sold = closed(&core, Cash::Base, None, false);
    sold.sells = vec![serde_json::from_value(json!({
        "request": {"venue": "bingx", "asset": sold.direction.asset, "side": "Sell", "qty": "10", "worst_price": "1", "deal_id": "s1", "route": null, "cash": "USDC"},
        "status": "Filled", "filled_qty": "10", "avg_price": "30", "fees": [], "venue_ref": "1", "chain": null, "finished_at": "2026-12-29T00:00:00Z"
    })).unwrap()];
    assert_eq!(held(&sold), ["USDC"], "продажа");
    // Выручка ждёт группу: части возврата нет.
    let mut wait = closed(&core, usdc(), None, false);
    wait.usdt_return = None;
    let group = |cur: Option<&str>| DealGroup { id: "s1".into(), wait: Some((v("bingx"), Decimal::from(300))), cur: cur.map(str::to_string), ..Default::default() };
    for cur in [None, Some("USDC")] {
        wait.group = Some(Box::new(group(cur)));
        assert_eq!(held(&wait), ["USDC"], "{cur:?}");
    }
    // Возврат начат и закончен — валюты нет.
    wait.group = Some(Box::new(DealGroup { id: "s1".into(), shared_in: Some("s1".into()), ..Default::default() }));
    wait.usdt_return = Some(part(Some("USDC"), true));
    assert!(held(&wait).is_empty() && !is_money(&core, &v("bingx"), "USDC"));
    // Одна валюта: та же часть без подписи ничего не держит.
    assert!(held(&closed(&core, Cash::Base, None, false)).is_empty());
}

/// Критик П3.2, О2: валюты берутся из набора незаконченных сделок, а не проходом по всей истории: сделки вне набора функция не видит.
#[tokio::test]
async fn currencies_read_only_unsettled_deals() {
    let core = core("sub-unsettled").await;
    rebuild::rebuild(&core).await;
    let x = deal(&core, "s1", COIN, named("USDC"));
    core.inner.deals.lock().unwrap().insert(x.id.clone(), x.clone());
    assert!(feed_hold::currencies(&core, &v("bingx")).is_empty(), "проход по истории");
    unsettled::track(&core, &x);
    assert_eq!(feed_hold::currencies(&core, &v("bingx")), ["USDC"]);
}

/// Критик П3.2, М6: приход валюты, которую убрали из списка, — деньги с адресом этой валюты, пока ею идёт возврат; без него — как есть.
#[tokio::test]
async fn arrival_of_removed_currency_is_money() {
    let core = core("sub-arrival").await;
    rebuild::rebuild(&core).await;
    let event = || Asset { chain: None, ticker: "USD1".into(), contract: None };
    let got = || venue_ticker::asset_back(&core, &v("bingx"), event()).contract;
    let mut x = closed(&core, Cash::Base, Some("USD1"), false);
    keep(&core, &x);
    rebuild::rebuild(&core).await;
    assert_eq!(got(), Some("0x8d0d000ee44948fc98c9b98a4fa4921476f08b0d".parse().unwrap()));
    x.usdt_return = Some(part(Some("USD1"), true));
    keep(&core, &x);
    assert!(!is_money(&core, &v("bingx"), "USD1"));
}

/// К31: список изменили — сброса подписки нет, стакан основной пары на месте; порядок пар из-за сделки её тоже не поднимает.
#[tokio::test]
async fn add_currency_keeps_books() {
    let core = core("sub-add").await;
    rebuild::rebuild(&core).await;
    let first = wanted(&core, &v("bingx"), VenueKind::Cex);
    {
        let mut subs = core.inner.subs.lock().unwrap();
        subs.reset(&v("bingx"));
        subs.begin(&v("bingx"), VenueKind::Cex, &first.0, &first.1);
        subs.done(&v("bingx"), first.clone(), Ok(()));
    }
    let to = json!(["USDT", "USDC"]);
    let at = chrono::Utc::now();
    let scope = Scope::Venue("bingx".into());
    let c = Change { name: "venue.quote_list".into(), scope, old: None, new: Some(to.clone()), by: "тест".into(), at };
    quote_switch::on_setting(&core, &c);
    assert!(core.inner.subs.lock().unwrap().have(&v("bingx")).is_some(), "сброса нет");
    list(&core, "bingx", Some(to)).await;
    rebuild::rebuild(&core).await;
    let both = wanted(&core, &v("bingx"), VenueKind::Cex);
    assert!(first.0.iter().all(|p| both.0.contains(p)), "прежние пары остаются");
    assert!(arb::core::ask::own_book(&core.inner.market.read().unwrap(), &v("bingx"), COIN, &Cash::Base).is_some());
    let mut subs = arb::core::sub_state::SubState::default();
    assert!(subs.begin(&v("bingx"), VenueKind::Cex, &both.0, &both.1));
    subs.done(&v("bingx"), both.clone(), Ok(()));
    keep(&core, &deal(&core, "s1", COIN, named("USDC")));
    let moved = wanted(&core, &v("bingx"), VenueKind::Cex);
    assert_ne!(both.0, moved.0, "пара сделки сменила место");
    assert!(!subs.begin(&v("bingx"), VenueKind::Cex, &moved.0, &moved.1));
}

#[tokio::test]
async fn coinex_is_subscribed_to_main_currency_only() {
    let core = core("sub-coinex").await;
    let mut all = kinds();
    all.push((v("coinex"), VenueKind::Cex));
    *core.inner.kinds.write().unwrap() = all;
    rebuild::rebuild(&core).await;
    let one = sub(&core, "coinex");
    assert!(one.0.len() > 100);
    list(&core, "coinex", Some(json!(["USDT", "USDC"]))).await;
    rebuild::rebuild(&core).await;
    let (pairs, loaded) = sub(&core, "coinex");
    assert!(loaded.is_empty() && pairs.iter().all(|p| !p.contains('/') && one.0.contains(p)));
}

/// CAKE торгуется только к USDC, RWA — к основной: DEX подписывает обе, CAKE — после RWA и USDT, хотя по алфавиту первая. Направления DEX ↔
/// биржа у CAKE есть в обе стороны (критик П3.1, М1).
#[tokio::test]
async fn old_coins_load_first() {
    let core = core("sub-dex").await;
    let mut all = kinds();
    all.push((v("bsc_dex"), VenueKind::Dex));
    *core.inner.kinds.write().unwrap() = all;
    let on = |id: &str| Scope::Venue(id.into());
    for (name, x) in [("venue.enabled", json!(true)), ("venue.quote_asset", json!("USDT"))] {
        core.inner.deps.settings.set(name, on("bsc_dex"), Some(x), "тест").await.unwrap();
    }
    for name in ["tax.max_buy_pct", "tax.max_sell_pct", "tax.max_transfer_pct"] {
        core.inner.deps.settings.set(name, Scope::Global, Some(json!("1")), "тест").await.unwrap();
    }
    pairs(&core, "bingx", vec![(COIN, Cash::Base), ("CAKE", named("USDC"))]);
    let nets = core.inner.networks.read().unwrap().clone();
    let cake = token(&nets, "bingx", "CAKE").unwrap();
    {
        let mut m = core.inner.market.write().unwrap();
        m.apply(book_event("bingx", "CAKE", named("USDC")));
        m.apply(pool_event(cake, usdt(&nets)));
        m.apply(multicur_registry_common::taxes_event("CAKE", cake, Some(0)));
    }
    let dex = |core: &Core| wanted(core, &v("bsc_dex"), VenueKind::Dex).0.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    rebuild::rebuild(&core).await;
    assert_eq!(dex(&core), ["RWA", "USDT"], "без списка — как раньше");
    list(&core, "bingx", Some(json!(["USDT", "USDC"]))).await;
    rebuild::rebuild(&core).await;
    assert_eq!(dex(&core), ["RWA", "USDT", "CAKE"]);
    let side = |v: &VenueId, c: &Cash| if let Cash::Named(t) = c { format!("{}/{t}", v.0) } else { v.0.clone() };
    let got: Vec<String> = coin(&core, "CAKE").directions().iter().map(|d| format!("{}>{}", side(&d.buy_on, &d.buy_cash), side(&d.sell_on, &d.sell_cash))).collect();
    assert_eq!(got, ["bingx/USDC>bsc_dex", "bsc_dex>bingx/USDC"]);
}

/// Критик П3.2, М4: справочника монет ещё нет — подписки только ради пары обмена нет; идёт сделка — её пара нужна сразу.
#[tokio::test]
async fn no_coins_no_subscription_unless_deal() {
    let core = core("sub-early").await;
    list(&core, "bingx", Some(json!(["USDT", "USDC"]))).await;
    rebuild::rebuild(&core).await;
    let x = deal(&core, "s1", COIN, named("USDC"));
    *core.inner.coins.write().unwrap() = Default::default();
    assert_eq!(sub(&core, "bingx"), (vec![], vec!["USDC".to_string()]));
    keep(&core, &x);
    assert_eq!(sub(&core, "bingx").0, ["USDC", "USDT/USDC", "RWA/USDC"]);
}

/// Критик О4/О5, М1: сети другой биржи пришли раньше — в справочнике только её монеты: подписки ради одной пары обмена у этой нет.
#[tokio::test]
async fn coins_of_other_exchange_do_not_subscribe_this_one() {
    let core = core("sub-other").await;
    list(&core, "bingx", Some(json!(["USDT", "USDC"]))).await;
    let mine = core.inner.networks.write().unwrap().remove(&v("bingx")).unwrap();
    rebuild::rebuild(&core).await;
    assert!(core.inner.coins.read().unwrap().iter().next().is_some(), "монеты gate в справочнике есть");
    assert_eq!(sub(&core, "bingx"), (vec![], vec!["USDC".to_string()]));
    core.inner.networks.write().unwrap().insert(v("bingx"), mine);
    rebuild::rebuild(&core).await;
    assert!(sub(&core, "bingx").0.contains(&"RWA".to_string()));
}

/// Критик О4/О5, О1: три валюты, каналов не хватает паре монеты к основной, а живая пара двух неосновных валют канал держит по праву: на каждый
/// новый приход справочника места верные — подписываться заново незачем. Вторая пара монеты на чужом месте видна, как прежде.
#[tokio::test]
async fn swap_of_two_other_currencies_is_not_a_wrong_seat() {
    use arb::core::subscribe_pairs::wrong_seats;
    let core = core("sub-three").await;
    list(&core, "bingx", Some(json!(["USDT", "USDC", "FDUSD"]))).await;
    let listed = |cut: &[(&str, Cash)], at| {
        let all = [(COIN, Cash::Base), (COIN, named("USDC")), ("FDUSD", Cash::Base), ("FDUSD", named("USDC")), ("USDC", Cash::Base)];
        let states = all.map(|(t, c)| multicur_registry_common::pair(t, c)).to_vec();
        let cut = cut.iter().map(|(t, c)| (t.to_string(), c.clone(), "нет места в каналах: 3 из 3".to_string())).collect();
        core.inner.market.write().unwrap().apply(multicur_registry_common::pairs_event_at("bingx", states, cut, at));
    };
    let short = [(COIN, Cash::Base), (COIN, named("USDC"))];
    let start = chrono::Utc::now();
    listed(&short, start);
    rebuild::rebuild(&core).await;
    let want = wanted(&core, &v("bingx"), VenueKind::Cex);
    assert!(want.0.iter().any(|p| p.to_string() == "FDUSD/USDC"), "{:?}", want.0);
    for n in 0..2 {
        listed(&short, start + chrono::Duration::seconds(n));
        assert_eq!(wrong_seats(&core, &v("bingx"), &want), None, "приход {n}");
    }
    listed(&short[..1], start);
    assert_eq!(wrong_seats(&core, &v("bingx"), &want), Some(start), "вторая пара монеты заняла место основной");
}

/// Критик П3.2, М8: «не вернулись» ждёт человека — валюта и пара обмена остаются, пара монеты места не держит.
#[tokio::test]
async fn not_returned_frees_seat_of_coin() {
    let core = core("sub-stuck").await;
    list(&core, "bingx", Some(json!(["USDT", "USDC"]))).await;
    rebuild::rebuild(&core).await;
    let mut x = closed(&core, named("USDC"), Some("USDC"), false);
    keep(&core, &x);
    list(&core, "bingx", None).await;
    rebuild::rebuild(&core).await;
    assert!(sub(&core, "bingx").0.contains(&"RWA/USDC".to_string()), "ждёт повтора");
    let cur = Some("USDC".to_string());
    x.usdt_return = Some(UsdtReturn::NotReturned { result_at_failure: None, amount: Decimal::from(300), at: v("bingx"), why: "сбой".into(), maybe_sent: None, cur, no: None });
    keep(&core, &x);
    let (all, loaded) = sub(&core, "bingx");
    assert!(!all.contains(&"RWA/USDC".to_string()) && all[..2] == ["USDC", "USDT/USDC"] && loaded == ["USDC"], "{all:?}");
}

/// Критик П3.2, М5: вторая пара монеты заняла канал, а монета без пары к основной осталась без него — места не те. Валюта одна, каналов
/// хватает или идёт сделка — стаканы не трогаются.
#[tokio::test]
async fn wrong_seats_are_seen_only_when_channels_are_short() {
    use arb::core::subscribe_pairs::wrong_seats;
    let core = core("sub-seat").await;
    let venue = v("bingx");
    let at = chrono::Utc::now();
    // CAKE — только к USDC; RWA — обе пары.
    let listed = |cut: Option<(&str, Cash)>| {
        let states = [(COIN, Cash::Base), (COIN, named("USDC")), ("CAKE", named("USDC"))].map(|(t, c)| multicur_registry_common::pair(t, c)).to_vec();
        let cut = cut.into_iter().map(|(t, c)| (t.to_string(), c, "нет места в каналах: 2 из 2".to_string())).collect();
        core.inner.market.write().unwrap().apply(multicur_registry_common::pairs_event_at("bingx", states, cut, at));
    };
    let wrong = || wrong_seats(&core, &venue, &wanted(&core, &venue, VenueKind::Cex));
    listed(Some(("CAKE", named("USDC"))));
    rebuild::rebuild(&core).await;
    assert_eq!(wrong(), None, "валюта одна");
    list(&core, "bingx", Some(json!(["USDT", "USDC"]))).await;
    rebuild::rebuild(&core).await;
    assert_eq!(wrong(), Some(at));
    let x = deal(&core, "s1", COIN, Cash::Base);
    keep(&core, &x);
    assert_eq!(wrong(), None, "идёт сделка");
    core.inner.deals.lock().unwrap().clear();
    listed(Some((COIN, named("USDC"))));
    assert_eq!(wrong(), None, "без канала — вторая пара: так и надо");
    listed(None);
    assert_eq!(wrong(), None, "каналов хватает");
}
