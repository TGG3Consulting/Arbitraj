//! Файл: tests/multicur_relay_single_770.rs
//! Что проверяет: решение 770, П7.2, часть 5 — у бота без списка валют перегон застрявшей монеты байт в байт тот же, что у прежней сборки (3f590460e): соседи на цели, отдельная сделка группы,
//! кнопка «Продать и перегнать», запрос цены, повторный выбор, закрытый вывод, монета на DEX, остаток, сделка в пути и подписка, сеть Base. Снимки
//! tests/data/multicur_770/single/relay_*.txt сняты этим же тестом на ней. Простые случаи — multicur_guard_770 single_currency_relay*.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,withdraw_closed,multicur_guard,multicur_cases}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_cases_common;
mod multicur_guard_common;
mod t533_common;
mod withdraw_closed_common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::stuck_reason::StuckReason;
use arb::core::types::*;
use arb::core::{Core, feed_hold, ledger, manual_relay, relay_value, stuck};
use deod_661_common::*;
use exec_range_common::{Range, alone, range};
use multicur_guard_common::{same, timeless};
use serde_json::json;

/// Стенд: монеты на bingx по `here`, цель `to` даёт `there`, продажи исполняются.
async fn stage(name: &str, (here, there): (&str, &str), to: &'static str) -> Range {
    let r = range(&format!("770r-{name}"), there, to, 1).await;
    r.way.cuts.lock().unwrap().clear();
    *r.s.bingx.0.bids.lock().unwrap() = level(here, "500000");
    if to != "bsc_dex" {
        *r.s.dex.0.bids.lock().unwrap() = level("0.0001", "1000000");
    }
    r.s.set("dex.net_currency", Some("bsc_dex"), json!("USDT")).await;
    r.settled().await;
    r
}

/// Сосед: `qty` монет едут на `to`. Отметка времени — впереди: он раньше нас.
fn rider(core: &Core, to: &str, qty: &str) {
    let mut x = deal("770-N", qty, "100");
    (x.at, x.step, x.transit_to) = (v(if to == "poloniex" { "bsc_dex" } else { "poloniex" }), Step::Transfer, Some(v(to)));
    x.updated_at = chrono::Utc::now() + chrono::Duration::hours(1);
    arb::core::unsettled::track(core, &x);
    core.inner.deals.lock().unwrap().insert(x.id.clone(), x);
}

/// Сети USDT у бирж стенда: возврат отдельной сделки считается по ним.
fn cash_nets(core: &Core) {
    let mut all = core.inner.networks.write().unwrap();
    for rows in all.values_mut() {
        let mut more: Vec<_> = rows.iter().filter(|i| i.asset.ticker == COIN).cloned().collect();
        more.iter_mut().for_each(|i| (i.asset.ticker, i.withdraw_fee, i.withdraw_min) = ("USDT".into(), Some(d("0.3")), Some(d("5"))));
        Arc::make_mut(rows).extend(more);
    }
}

/// Застрявшая сделка — до конца: хронология, выводы, ордера на цели, журнал перегона.
async fn whole(r: &Range, mut x: Deal) -> Vec<String> {
    let id = x.id.clone();
    x.step = Step::Stuck;
    ledger::save(&r.s.core, &x).await;
    let left = StuckReason::Partial(x.qty);
    stuck::handle_as_is(&r.s.core, x, left).await;
    shown(r, &id).await
}

async fn shown(r: &Range, id: &str) -> Vec<String> {
    let x = r.s.saved(id);
    let mut t: Vec<String> = x.timeline.iter().map(|l| l.1.clone()).collect();
    t.push(format!("шаг {:?}, место {}, монет {}, выручка {}, затраты {}", x.step, x.at.0, x.qty, x.proceeds, x.spent));
    t.push(format!("вывод {:?}, ордера здесь {:?}, на цели {:?}", r.sent(), r.s.orders(), r.there()));
    t.extend(r.journal().await.into_iter().filter(|(kind, _)| matches!(kind.as_str(), "core.relay" | "core.manual_relay")).map(|(_, text)| format!("журнал: {text}")));
    t
}

fn has(t: &[String], what: &str) -> bool {
    t.iter().any(|x| x.contains(what))
}

/// Раньше нас на цели продадут другие наши монеты: глубины не хватает — остаёмся; хватает — едем, оценка после них. Цель — биржа и DEX.
#[test]
fn neighbours_on_the_target() {
    alone(async {
        let mut t = vec![];
        for (to, depth, goes) in [("poloniex", "40000", false), ("poloniex", "500000", true), ("bsc_dex", "40000", false), ("bsc_dex", "500000", true)] {
            let r = stage(&format!("near-{to}-{depth}"), ("0.0060", "0.0085"), to).await;
            let shop = if to == "poloniex" { &r.s.polo } else { &r.s.dex };
            *shop.0.bids.lock().unwrap() = [level("0.0085", depth), level("0.0010", "500000")].concat();
            rider(&r.s.core, to, "40000");
            let got = whole(&r, deal("770-P1", LEFT, "200")).await;
            assert!(has(&got, "раньше нас продадут наши сделки 770-N"), "{to} {depth}: {got:#?}");
            assert_eq!(has(&got, "вывод [\"bingx\"]"), goes, "{to} {depth}: {got:#?}");
            t.push(format!("== {to} {depth}"));
            t.extend(got);
        }
        same("relay_near", &t);
    });
}

/// Сделка вышла из группы: её выручку возвращать отдельно, и у цели, и здесь. При 0.006035 цель лучше «здесь» на 0,18 USDT: без прежней продажи вывод
/// один у обеих сторон — едет; с нею выручка «здесь» уйдёт тем же выводом, что и прежняя, а с цели — вторым за 0,3 — не едет.
#[test]
fn separate_deal_pays_its_return() {
    alone(async {
        let mut t = vec![];
        for (there, sold) in [("0.0085", false), ("0.0085", true), ("0.006035", false), ("0.006035", true)] {
            let r = stage(&format!("own-{there}-{sold}"), ("0.0060", there), "poloniex").await;
            r.s.set("usdt_return.mode", None, json!("per_trade")).await;
            r.settled().await;
            cash_nets(&r.s.core);
            let mut x = if sold { rest("770-P1", LEFT, "1000", "40") } else { deal("770-P1", LEFT, "200") };
            let mut g = DealGroup::new("770-P1");
            g.left = true;
            x.group = Some(Box::new(g));
            let got = whole(&r, x).await;
            t.push(format!("== {there}, прежняя продажа {sold}"));
            t.extend(got);
        }
        same("relay_own", &t);
    });
}

/// «Продать и перегнать»: на цели лучше; здесь лучше; здесь видна только часть; хвост здесь дёшев. И сама запись сделки в пути.
#[test]
fn button_chooses_as_before() {
    alone(async {
        let mut t = vec![];
        for (name, here, there, want) in [
            ("there", vec![("0.0060", "500000")], "0.0080", "выбор — перегон на poloniex"),
            ("here", vec![("0.0080", "500000")], "0.0060", "выбор — продать здесь"),
            ("part", vec![("0.0080", "10000")], "0.0060", "выбор — "),
            ("lot", vec![("0.0080", "20000"), ("0.0010", "500000")], "0.0060", "выбор — "),
        ] {
            let r = stage(&format!("button-{name}"), ("0.0060", there), "poloniex").await;
            *r.s.bingx.0.bids.lock().unwrap() = here.iter().flat_map(|(p, q)| level(p, q)).collect();
            let seen = Arc::new(Mutex::new(vec![]));
            let (core, kept) = (r.s.core.clone(), seen.clone());
            r.way.on("address poloniex", Box::new(move || kept.lock().unwrap().extend(core.deals().iter().map(timeless))));
            let mut x = deal("770-P1", LEFT, "200");
            x.return_usdt = true;
            ledger::save(&r.s.core, &x).await;
            manual_relay::run(&r.s.core, x).await;
            let got = shown(&r, "770-P1").await;
            assert!(has(&got, want), "{name}: {got:#?}");
            t.push(format!("== {name}"));
            t.extend(got);
            t.extend(seen.lock().unwrap().iter().map(|x| format!("в пути: {x}")));
        }
        same("relay_button", &t);
    });
}

/// Запрос цены: текст и какие кнопки.
#[test]
fn price_request_answers_as_before() {
    alone(async {
        let mut t = vec![];
        for (name, here, there, near) in [("there", "0.0060", "0.0080", false), ("here", "0.0080", "0.0060", false), ("near", "0.0060", "0.0080", true)] {
            let r = stage(&format!("ask-{name}"), (here, there), "poloniex").await;
            r.s.set("notify.dialog_ttl_s", None, json!(600)).await;
            r.settled().await;
            cash_nets(&r.s.core);
            if near {
                rider(&r.s.core, "poloniex", "40000");
            }
            let mut x = deal("770-P1", LEFT, "200");
            x.step = Step::Halted;
            ledger::save(&r.s.core, &x).await;
            let got = r.s.core.sale_price_query("d.770-P1").await;
            let got = got.map(|q| (q.text, q.best_venue, q.at_origin, q.here.is_some(), q.away.is_some()));
            t.push(format!("== {name}: {got:?}"));
        }
        same("relay_ask", &t);
    });
}

/// Перегон сорвался до запроса вывода — один повторный выбор; биржа вывод отклонила — продажа здесь; вывод закрыт до срока — ждём или продаём.
#[test]
fn failures_of_the_way_are_as_before() {
    alone(async {
        let mut t = vec![];
        for name in ["address", "refused"] {
            let r = stage(&format!("fail-{name}"), ("0.0060", "0.0085"), "poloniex").await;
            if name == "address" {
                *r.way.no_address.lock().unwrap() = 1;
            } else {
                *r.way.refuse.lock().unwrap() = true;
            }
            let got = whole(&r, deal("770-P1", LEFT, "200")).await;
            t.push(format!("== {name}"));
            t.extend(got);
        }
        for (there, waits) in [("0.0120", true), ("0.0079", false)] {
            let c = withdraw_closed_common::case(&format!("770r-{there}"), there, 1).await;
            c.lock.shut(Duration::from_secs(2));
            ledger::save(&c.r.s.core, &withdraw_closed_common::loss()).await;
            stuck::handle_as_is(&c.r.s.core, withdraw_closed_common::loss(), StuckReason::Unprofitable).await;
            let lines = c.r.s.lines(REST);
            assert_eq!(has(&lines, withdraw_closed_common::WAITS), waits, "{there}: {lines:#?}");
            t.push(format!("== закрыт, там {there}: {:?}, уехало {:?}", c.end(), c.moved()));
        }
        same("relay_fail", &t);
    });
}

/// Монета на кошельке DEX: на биржу дороже — едет; дешевле — здесь. Остаток после частичной продажи — сравнение со всеми целями.
#[test]
fn coin_on_the_wallet_and_the_rest() {
    alone(async {
        let mut t = vec![];
        for (here, there) in [("0.0060", "0.0085"), ("0.0085", "0.0060")] {
            let r = stage(&format!("dex-{here}"), ("0.0001", there), "poloniex").await;
            *r.s.dex.0.bids.lock().unwrap() = level(here, "1000000");
            *r.s.dex.0.coin.lock().unwrap() = d(LEFT);
            for (name, x) in [("venue.status_poll_ms", json!(10)), ("transfer.max_time_s", json!(60)), ("profit.transit_mode", json!("manual")), ("profit.transit_manual_s", json!(16))] {
                r.s.set(name, Some("bsc_dex"), x).await;
            }
            r.settled().await;
            r.s.coins(true, &["bsc_dex", "poloniex"]);
            r.s.units_known();
            for i in 0..60 {
                let (p, t) = (if i % 2 == 0 { d("0.0078") } else { d("0.0078234") }, chrono::Utc::now() - chrono::Duration::seconds(600 - i * 10));
                r.s.core.inner.vol.lock().unwrap().sample(&v("poloniex"), &asset(), &Cash::Base, Side::Sell, &v("bsc_dex"), p, t, Some(60));
            }
            let mut x = deal("770-P1", LEFT, "200");
            x.at = v("bsc_dex");
            let got = whole(&r, x).await;
            t.push(format!("== DEX, здесь {here}, там {there}"));
            t.extend(got);
        }
        for (here, there) in [("0.0080", "0.0077"), ("0.0070", "0.0085")] {
            let r = stage(&format!("rest-{here}"), (here, there), "poloniex").await;
            let got = whole(&r, rest("770-P1", LEFT, "82216.39", "700")).await;
            t.push(format!("== остаток, здесь {here}, там {there}"));
            t.extend(got);
        }
        same("relay_rest", &t);
    });
}

/// Кто держит поток биржи, пока монета едет на третью: покупка — DEX, продажа — bingx, едет на poloniex.
#[test]
fn feed_is_held_as_before() {
    alone(async {
        let r = stage("feed", ("0.0070", "0.0085"), "poloniex").await;
        let mut t = vec![];
        for step in [Step::Transfer, Step::Selling] {
            let mut x = deal("770-P1", LEFT, "200");
            (x.step, x.transit_to) = (step, Some(v("poloniex")));
            if step == Step::Selling {
                (x.at, x.transit_to) = (v("poloniex"), None);
            }
            ledger::save(&r.s.core, &x).await;
            for at in ["bingx", "poloniex", "bsc_dex"] {
                let held: Vec<_> = feed_hold::holders(&r.s.core, &v(at)).into_iter().map(|(id, a, cash)| (id, a.ticker, cash)).collect();
                t.push(format!("{step:?} {at}: {held:?}, валюты {:?}", feed_hold::currencies(&r.s.core, &v(at))));
            }
        }
        same("relay_feed", &t);
    });
}

/// Оценка цели в сетях BSC и Base, биржи в USDT и в USDC: выручка, валовая, деньги и средняя.
#[test]
fn target_value_in_each_network() {
    use multicur_cases_common::{BASE, BSC, Desk, X};
    multicur_cases_common::big(async {
        let mut t = vec![];
        for (net, main) in [(BSC, "USDT"), (BSC, "USDC"), (BASE, "USDC"), (BASE, "USDT")] {
            let desk = Desk::new(&format!("770r-{}-{main}", net.dex), net, main, &[]).await;
            desk.price(net.dex, X, net.d, "1.0050");
            desk.price("mexc", X, main, "1");
            desk.price("bingx", X, main, "1.0100");
            let way = desk.way(("mexc", main), ("bingx", main));
            // Единицы монеты читает фоновая задача ядра: первый вопрос ставит её в очередь.
            let seen = || relay_value::value_parts(&desk.core, &way.buy_on, &way.sell_on, &way.asset, d("500"), None);
            for _ in 0..500 {
                let _ = arb::core::settlement_unit::ratio(&desk.core, &way);
                if seen().await.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            for (from, to) in [("mexc", "bingx"), ("bingx", "mexc"), ("mexc", net.dex), (net.dex, "bingx")] {
                for qty in ["500", "3"] {
                    let got = relay_value::value_parts(&desk.core, &v(from), &v(to), &way.asset, d(qty), None).await;
                    let got = got.map(|p| (p.net, p.proceeds, p.cash, p.avg, p.crowded));
                    t.push(format!("{} {main}, {from} → {to}, {qty}: {got:?}", net.dex));
                }
            }
        }
        same("relay_nets", &t);
    });
}
