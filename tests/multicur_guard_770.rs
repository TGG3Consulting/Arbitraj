//! Файл: tests/multicur_guard_770.rs
//! Что делает: решение 770, раздел 12.3 проекта — у каждого файла под сторожами 521 и 579, который решение изменило, при одной
//! валюте результат тот же, что у прежней сборки: по тесту single_currency_<файл>. Сценарий идёт на живом ядре со стендом (или на
//! записанном стакане CAKE), итог — хронология, ордера, числа, отказы — сверяется со снимком прежней сборки
//! (tests/data/multicur_770/single). Проверка механизма: ответы площадок составлены по контракту шлюза, стаканы — запись DEOD
//! 23.12.2026 и CAKE 23.10.2026.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,size,sieve,buy_bound,multicur_guard}_common, arb::core.

mod buy_bound_common;
mod deod_661_common;
mod exec_range_common;
mod multicur_guard_common;
mod sieve_common;
mod size_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use arb::core::costs::{self, Calc};
use arb::core::dirctx::DirCtx;
use arb::core::frozen::Frozen;
use arb::core::precheck_fast::Opts;
use arb::core::sell::{BUTTON, market, sell_or_stuck};
use arb::core::types::*;
use arb::core::{
    buy_bound_read, costs_quote, costs_types, executor, ledger, precheck, precheck_sell, precheck_withdraw, price_band, relay, relay_part, relay_part_target,
    relay_reserve, relay_value, sell_fresh, sell_rest, sell_split, trade_ops,
};
use arb::gateway::price_band::PriceBand;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use exec_range_common::{alone, range};
use multicur_guard_common::{Desk, desk, dex, levels, same, shim, timeless, way};
use serde_json::json;
use size_common::Rec;

/// Ордера стенда строками: рыночный ли, запрос.
fn orders(s: &Stand) -> Vec<String> {
    let all = s.bingx.0.orders.lock().unwrap();
    all.iter().map(|(r, m)| format!("ордер bingx рыночный={m} {}", timeless(r))).collect()
}

/// Сделка после сценария: шаг, количества, деньги, хронология, ордера.
fn told(s: &Stand, id: &str) -> Vec<String> {
    let x = s.saved(id);
    let mut out = vec![format!("{:?} на {} осталось {} пыль {} выручка {} потрачено {}", x.step, x.at.0, x.qty, x.dust, x.proceeds, x.spent)];
    out.extend(s.lines(id));
    out.extend(orders(s));
    out
}

async fn sold(name: &str, bids: shop::Bids, x: arb::core::deal::Deal, replies: &[Reply]) -> (Stand, Vec<String>) {
    let s = stand(&format!("770-{name}"), bids).await;
    s.replies(replies);
    let id = x.id.clone();
    sell_or_stuck(&s.core, x).await;
    let t = told(&s, &id);
    (s, t)
}

// ---------------------------------------------------------------- продажа: стенд DEOD

#[test]
fn single_currency_sell() {
    alone(async {
        let (_, mut t) = sold("sell-all", level("0.0121", "200000"), deal("770-S1", Q, "960"), &[]).await;
        let s = stand("770-sell-button", frame(N75)).await;
        ledger::save(&s.core, &deal("770-S2", Q, "960")).await;
        market(&s.core, deal("770-S2", Q, "960"), BUTTON).await;
        t.extend(told(&s, "770-S2"));
        same("sell", &t);
    });
}

#[test]
fn single_currency_sell_split() {
    alone(async {
        let (_, mut t) = sold("split-67", frame(N67), deal("770-L1", Q, "960"), &[]).await;
        t.extend(sold("split-21", frame(N21), deal("770-L2", Q, "960"), &[]).await.1);
        let rows = frame(N67);
        for (q, border) in [("100", "0.0122"), (Q, "0.0122"), (Q, "0.0001"), (Q, "1")] {
            let got = sell_split::walk(&rows, d(q), d(border));
            t.push(format!("проход {q} до {border}: {got:?}, в пределах пары {:?}", sell_split::fit(&rows, got.0, &pair(Some("500")))));
        }
        same("sell_split", &t);
    });
}

#[test]
fn single_currency_sell_range_run() {
    alone(async {
        let s = stand("770-range-part", level("0.0121", "200000")).await;
        s.replies(&[Reply::Refuse("price")]);
        s.bingx.0.after_order.lock().unwrap().push_back(frame(N67));
        sell_or_stuck(&s.core, deal("770-R1", Q, "960")).await;
        let mut t = told(&s, "770-R1");
        t.extend(sold("range-market", level("0.0121", "200000"), deal("770-R2", Q, "960"), &[Reply::Refuse("price")]).await.1);
        t.extend(sold("range-twice", frame(N67), deal("770-R3", Q, "960"), &[Reply::Refuse("price"), Reply::Refuse("price")]).await.1);
        same("sell_range_run", &t);
    });
}

#[test]
fn single_currency_sell_rest() {
    alone(async {
        let s = both("770-rest", "0.0070", "0.0078").await;
        let x = tail();
        let mut t = vec![format!("себестоимость {}", match sell_rest::cost(&s.core, &x) {
            sell_rest::Cost::Per(e) => e.to_string(),
            sell_rest::Cost::Unknown(why) => why,
            sell_rest::Cost::NoBuy => "покупки нет".into(),
        })];
        for (q, v) in [(LEFT, "300"), (LEFT, "200"), ("1000", "9")] {
            t.push(format!("{q} за {v}: годится {} убыток {:?}", sell_rest::ok(&s.core, &x, d(q), d(v)), sell_rest::loss(&s.core, &x, d(q), d(v))));
        }
        for (q, price) in [(LEFT, "0.0070"), ("5000", "0.0080")] {
            t.push(format!("там за {q} по {price}: {:?}", sell_rest::there(&s.core, &x, d(q), d(price))));
        }
        t.extend(run(&s, tail()).await);
        t.extend(told(&s, REST));
        same("sell_rest", &t);
    });
}

#[test]
fn single_currency_sell_fresh() {
    alone(async {
        let s = stand("770-fresh", frame(N67)).await;
        let x = deal("770-F1", Q, "960");
        let (_, q, book) = trade_ops::deal_quote(&s.core, &x).await.unwrap();
        let worst = arb::core::worst::worst_of(&x.at, &book.unwrap(), Side::Sell, x.qty).unwrap().price;
        let mut t = vec![format!("средняя {} худшая {worst}", q.avg_price)];
        // Цена другая — повтор сразу; та же — ждёт, пока стакан не сменится.
        t.push(format!("другая: {}", sell_fresh::wait_new_worst(&s.core, &x, d("1")).await));
        let refused = d(&worst.to_string());
        let (core, y) = (s.core.clone(), x.clone());
        let wait = tokio::spawn(async move { sell_fresh::wait_new_worst(&core, &y, refused).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        t.push(format!("та же — ждёт: {}", !wait.is_finished()));
        *s.bingx.0.bids.lock().unwrap() = level("0.0121", "200000");
        while !wait.is_finished() {
            let _ = s.core.inner.coin_ticks.send(asset());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        t.push(format!("сменилась: {}", wait.await.unwrap()));
        same("sell_fresh", &t);
    });
}

#[test]
fn single_currency_trade_ops() {
    alone(async {
        let s = stand("770-ops", frame(N67)).await;
        let (a, b, mut t) = (asset(), v("bingx"), vec![]);
        for q in ["100", "50000", Q, "99000000000"] {
            match trade_ops::sell_quote(&s.core, None, &b, &a, d(q)).await {
                Ok((net, q, book)) => t.push(format!("чистыми {net} {} стакан {}", timeless(&q), book.is_some())),
                Err(e) => t.push(format!("отказ {}", e.message)),
            }
        }
        let acc = DexAccountId("w".into());
        let dex = trade_ops::sell_value(&s.core, Some(&acc), &v("bsc_dex"), &a, d("1000")).await;
        t.push(format!("DEX {:?}", dex.map(|(v, q)| (v, timeless(&q)))));
        let show = |(r, w): (Result<TradeResult, arb::core::op_error::OpError>, Option<arb::core::worst::Worst>)| {
            let w = w.map(|w| format!("{} rest={} plan={}", w.price, w.rest, w.plan));
            format!("{} худшая {w:?}", r.map_or_else(|e| e.message, |r| timeless(&r)))
        };
        let q = d("1000");
        let book = shim::book(&s.core, &b, &a, Side::Sell).await.ok();
        t.push(show(shim::trade_seen(&s.core, &b, &a, Side::Sell, q, d("0.0122"), None, None, book).await));
        t.push(show(shim::trade_seen(&s.core, &b, &a, Side::Sell, q, d("0.0122"), Some(d("0.0123")), None, None).await));
        t.push(show(shim::trade_seen(&s.core, &b, &a, Side::Buy, q, d("0.0122"), None, None, None).await));
        t.push(show(shim::trade_seen(&s.core, &b, &a, Side::Buy, q, d("0.0122"), Some(d("0.0125")), Some(d("12")), None).await));
        t.push(show(shim::trade_seen(&s.core, &b, &a, Side::Buy, q, d("0.0122"), Some(d("0.0125")), Some(d("13")), None).await));
        t.extend(orders(&s));
        same("trade_ops", &t);
    });
}

#[test]
fn single_currency_worst() {
    alone(async {
        let (d1, a) = (desk("worst").await, asset());
        let core = &d1.r.s.core;
        let mut t = vec![];
        for (at, side, q, avg) in [
            ("bingx", Side::Buy, "100", "0.0080"), ("bingx", Side::Buy, "7000", "0.0081"), ("bingx", Side::Buy, "9000000", "0.0081"),
            ("poloniex", Side::Sell, "9000", "0.0095"), ("poloniex", Side::Sell, "9001", "0.0094"), ("bsc_dex", Side::Sell, "10", "0.0078"),
            ("bsc_dex", Side::Buy, "10", "0.0078"), ("net", Side::Buy, "10", "0.0078"),
        ] {
            t.push(format!("{at} {side:?} {q}: план {:?}", shim::worst_price(core, &v(at), &a, side, d(q), d(avg))));
            let w = shim::worst_order(core, &v(at), &a, side, d(q), d(avg)).await;
            t.push(format!("ордер {:?}", w.map(|w| (w.price.to_string(), w.rest, w.plan)).map_err(|e| e.message)));
        }
        let w = arb::core::worst::of_plan(costs_plan().buy_worst_own());
        t.push(format!("из плана {} {} {}", w.price, w.plan, w.rest));
        same("worst", &t);
    });
}

/// Поток устарел — снимок REST; параллельный вызов ждёт тот же запрос; после ордера снимок забыт.
async fn books(name: &str, together: bool) -> (Desk, Vec<String>) {
    let d1 = desk(name).await;
    let (core, a, b) = (d1.r.s.core.clone(), asset(), v("bingx"));
    let mut t = vec![];
    let show = |r: Result<arb::core::exec_book::Book, arb::core::op_error::OpError>| r.map(|b| b.rest).map_err(|e| e.message);
    t.push(format!("поток: {:?}", show(shim::book(&core, &b, &a, Side::Buy).await)));
    d1.till.stale.store(true, Ordering::SeqCst);
    if together {
        let (x, y) = tokio::join!(shim::book(&core, &b, &a, Side::Buy), shim::book(&core, &b, &a, Side::Buy));
        t.push(format!("вместе: {:?} {:?}, запросов {}", show(x), show(y), d1.till.rest.load(Ordering::SeqCst)));
    }
    let x = shim::book(&core, &b, &a, Side::Buy).await;
    t.push(format!("REST: {}", timeless(&shim::priced(x.as_ref().unwrap(), d("7000")).await)));
    t.push(format!("ещё раз: {:?}, запросов {}", show(shim::book(&core, &b, &a, Side::Buy).await), d1.till.rest.load(Ordering::SeqCst)));
    shim::forget(&core, &b, &a, Side::Buy);
    t.push(format!("забыт: {:?}, запросов {}", show(shim::book(&core, &b, &a, Side::Buy).await), d1.till.rest.load(Ordering::SeqCst)));
    d1.r.s.set("venue.book_stale_ms", Some("bingx"), serde_json::json!(1)).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    t.push(format!("срок 1 мс: {:?}, запросов {}", show(shim::book(&core, &b, &a, Side::Buy).await), d1.till.rest.load(Ordering::SeqCst)));
    (d1, t)
}

#[test]
fn single_currency_exec_book() {
    alone(async { same("exec_book", &books("book", false).await.1) });
}

#[test]
fn single_currency_exec_book_flight() {
    alone(async { same("exec_book_flight", &books("flight", true).await.1) });
}

// ---------------------------------------------------------------- перегон

/// Сделка на bingx, цель bsc_dex или poloniex: здесь глубины на часть.
async fn relay(name: &str) -> (Desk, arb::core::deal::Deal) {
    let d1 = desk(name).await;
    let x = deal("770-P1", LEFT, "200");
    *d1.r.s.bingx.0.bids.lock().unwrap() = levels(&[("0.0080", "10000"), ("0.0070", "5000")]);
    *d1.r.s.bingx.0.coin.lock().unwrap() = d(LEFT);
    ledger::save(&d1.r.s.core, &x).await;
    (d1, x)
}

/// Цели перегона: как есть; у poloniex закрыта продажа, ввод, сама монета. Снимок снят на 4bb1eda20 — до П3.1 файл решением не менялся.
#[test]
fn single_currency_relay() {
    alone(async {
        let (d1, x) = relay("targets").await;
        let core = &d1.r.s.core;
        let set = |f: fn(&mut arb::core::registry::Presence)| {
            let mut book = core.inner.coins.write().unwrap();
            for c in std::sync::Arc::make_mut(&mut book.live) {
                c.presence.iter_mut().filter(|p| p.venue.0 == "poloniex").for_each(f);
            }
        };
        let mut t = vec![format!("как есть: {:?}", relay::targets_why(core, &x))];
        set(|p| p.can_sell = false);
        t.push(format!("продажа закрыта: {:?}", relay::targets_why(core, &x)));
        set(|p| (p.can_sell, p.can_receive) = (true, false));
        t.push(format!("ввод закрыт: {:?}", relay::targets_why(core, &x)));
        set(|p| (p.can_receive, p.excluded) = (true, vec![arb::core::registry::Exclusion::NoSpotBook]));
        t.push(format!("монеты нет: {:?}", relay::targets_why(core, &x)));
        same("relay", &t);
    });
}

/// Сделка застряла на bingx: режим застрявшей монеты до конца.
async fn stuck(s: &Stand, x: arb::core::deal::Deal) -> Vec<String> {
    let id = x.id.clone();
    ledger::save(&s.core, &x).await;
    let left = arb::core::stuck_reason::StuckReason::Partial(x.qty);
    arb::core::stuck::handle_as_is(&s.core, x, left).await;
    told(s, &id)
}

/// Застрявшая сделка (вложено 200, потрачено 18) на bingx по `here`; poloniex даёт `there`, DEX — почти ничего. Вывод на poloniex и зачисление работают. Возвращает хронологию, ордера
/// и вывод.
async fn towards(name: &str, (here, there): (&str, &str), set: &[(&str, Option<&str>, serde_json::Value)]) -> Vec<String> {
    let r = range(&format!("770-{name}"), there, "poloniex", 1).await;
    r.way.cuts.lock().unwrap().clear();
    *r.s.bingx.0.bids.lock().unwrap() = levels(&[(here, "500000")]);
    *r.s.dex.0.bids.lock().unwrap() = levels(&[("0.0001", "1000000")]);
    r.s.set("dex.net_currency", Some("bsc_dex"), json!("USDT")).await;
    for (key, at, x) in set {
        r.s.set(key, *at, x.clone()).await;
        if *key == "venue.quote_asset" {
            *r.s.polo.0.cur.lock().unwrap() = "USDC";
        }
    }
    r.settled().await;
    let mut x = deal("770-P1", LEFT, "200");
    x.step = arb::core::deal::Step::Stuck;
    let mut t = stuck(&r.s, x).await;
    t.push(format!("вывод {:?}, ордера на цели {:?}", r.sent(), r.there()));
    t.extend(r.journal().await.into_iter().filter(|(kind, _)| kind == "core.relay").map(|(_, text)| format!("журнал: {text}")));
    t
}

/// Есть ли в хронологии такая строка.
fn has(t: &[String], what: &str) -> bool {
    t.iter().any(|x| x.contains(what))
}

/// Перегон от выбора цели до продажи на ней: цель лучше; здесь лучше; цели невыгодны. Снимок снят на 3f590460e: неизменность — относительно него (до решения 770 файл менялся в П3.1 и П8.1).
#[test]
fn single_currency_relay_run() {
    alone(async {
        let mut t = vec![];
        for (name, prices, goes) in [("run-there", ("0.0040", "0.0080"), true), ("run-here", ("0.0060", "0.0050"), false), ("run-none", ("0.0060", "0.0001"), false)] {
            let got = towards(name, prices, &[]).await;
            assert_eq!(has(&got, "вывод [\"bingx\"]"), goes, "{name}: {got:#?}");
            assert_eq!(has(&got, "Sell на poloniex"), goes, "{name}: {got:#?}");
            assert!(!has(&got, "перегон не ищем"), "{name}: {got:#?}");
            t.push(format!("== {prices:?}"));
            t.extend(got);
        }
        same("relay_run", &t);
    });
}

/// Цель в другой валюте: возврат нужен — не годится, причина в хронологии; возврат не в каждой сделке — годится, монета едет. Снимок снят на 3f590460e, файл там — как до решения 770.
#[test]
fn single_currency_relay_currency() {
    alone(async {
        let mut t = vec![];
        for (mode, goes) in [("per_trade", false), ("separate", true)] {
            let set = [("usdt_return.mode", None, json!(mode)), ("venue.quote_asset", Some("poloniex"), json!("USDC"))];
            let got = towards(&format!("cur-{mode}"), ("0.0040", "0.0080"), &set).await;
            assert_eq!(has(&got, "конвертаций между валютами нет"), !goes, "{mode}: {got:#?}");
            assert_eq!(has(&got, "вывод [\"bingx\"]"), goes, "{mode}: {got:#?}");
            t.push(format!("== возврат {mode}"));
            t.extend(got);
        }
        same("relay_currency", &t);
    });
}

/// Выручка чистыми у обычной сделки и у вышедшей из группы (минус её возврат); продажа сразу после чужой: стакан старше её конца — ждёт следующего, новее — берёт сразу. Снимок снят на
/// 3f590460e, файл там — как до решения 770.
#[test]
fn single_currency_sell_turn_fresh() {
    alone(async {
        use arb::core::sell_turn_fresh::{Use, quote_with, value};
        let s = both("770-turn-fresh", "0.0100", "0.0070").await;
        s.set("usdt_return.mode", None, json!("per_trade")).await;
        s.set("dex.net_currency", Some("bsc_dex"), json!("USDT")).await;
        s.set("feed.stale_after_ms", Some("bingx"), json!(20_000)).await;
        s.settled().await;
        // Вывод USDT с bingx: комиссия 1.
        {
            let mut all = s.core.inner.networks.write().unwrap();
            let rows = std::sync::Arc::make_mut(all.get_mut(&v("bingx")).unwrap());
            let mut x = rows[0].clone();
            (x.asset.ticker, x.asset.contract, x.network) = ("USDT".into(), None, "BEP20".into());
            (x.withdraw_enabled, x.withdraw_fee, x.withdraw_fee_pct, x.withdraw_min, x.withdraw_max) = (true, Some(d("1")), None, Some(d("5")), None);
            rows.push(x);
        }
        let mut x = deal("770-T1", LEFT, "250");
        let (whole, q) = value(&s.core, &x).await.unwrap();
        let mut g = arb::core::deal_group::DealGroup::new("770-T0");
        g.left = true;
        x.group = Some(Box::new(g));
        let (left, _) = value(&s.core, &x).await.unwrap();
        assert_eq!(whole - left, d("1"), "вычтен свой возврат");
        let mut t = vec![format!("обычная {whole} по {}, вышла из группы {left}", q.avg_price)];
        *s.bingx.0.coin.lock().unwrap() = d("27000");
        for id in ["770-T2", "770-T3", "770-T4"] {
            ledger::save(&s.core, &deal(id, "9000", "70")).await;
        }
        let next = s.saved("770-T3");
        for (what, sells, first, want) in [("стакан новее продажи", Some("770-T2"), 1, 1), ("стакан старше продажи", Some("770-T4"), -1, 2), ("продажу стакан уже показал", None, -1, 1)] {
            if let Some(id) = sells {
                sell_or_stuck(&s.core, s.saved(id)).await;
                t.extend(told(&s, id));
            }
            let sold = s.saved(sells.unwrap_or("770-T4")).sells[0].finished_at;
            let (asked, core) = (AtomicUsize::new(0), &s.core);
            let read = || {
                // Первый ответ — стакан на секунду старше конца чужой продажи, следующий — новее; тик монеты будит ожидание.
                let n = asked.fetch_add(1, Ordering::SeqCst) as i64;
                let (at, next) = (sold + chrono::Duration::seconds(first + 2 * n), next.clone());
                let core = core.clone();
                async move {
                    let got = trade_ops::deal_quote(&core, &next).await;
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        let _ = core.inner.coin_ticks.send(asset());
                    });
                    got.map(|(v, q, b)| (v, Quote { at, ..q }, b))
                }
            };
            let mut turn = arb::core::sell_turn::take(&next.at, &next.direction.asset).await;
            let (_, q, _) = quote_with(core, &next, &mut turn, Use::Sale, read).await.unwrap();
            let n = asked.load(Ordering::SeqCst);
            assert_eq!(n, want, "{what}");
            t.push(format!("{what}: стакан читали {n} раз, взят {} с от конца продажи", (q.at - sold).num_seconds()));
        }
        same("sell_turn_fresh", &t);
    });
}

/// Возврат отдельной сделки в оценке продажи: прежняя продажа на той же бирже едет одним выводом с этой, на другой — своим.
#[test]
fn single_currency_sale_return() {
    alone(async {
        use arb::core::sell_turn_fresh::value;
        let s = both("770-sale-return", "0.0100", "0.0070").await;
        s.set("usdt_return.mode", None, json!("per_trade")).await;
        s.set("dex.net_currency", Some("bsc_dex"), json!("USDT")).await;
        s.settled().await;
        let mut t = vec![];
        {
            // Прежняя продажа на poloniex, а его сеть не задана: стоимость возврата не посчитать.
            let mut x = tail();
            x.sells[0].request.venue = v("poloniex");
            let mut g = arb::core::deal_group::DealGroup::new("770-V8");
            g.left = true;
            x.group = Some(Box::new(g));
            t.push(format!("сеть не задана: {:?}", value(&s.core, &x).await.map(|x| x.0)));
        }
        s.set("venue.bsc_network", Some("poloniex"), json!("BEP20")).await;
        s.settled().await;
        {
            // Сети вывода USDT в справочнике нет: стоимость возврата не посчитать.
            let mut x = deal("770-V0", LEFT, "250");
            let mut g = arb::core::deal_group::DealGroup::new("770-V9");
            g.left = true;
            x.group = Some(Box::new(g));
            t.push(format!("сети нет: {:?}", value(&s.core, &x).await.map(|x| x.0)));
            assert!(t.iter().all(|x| x.contains("стоимость отдельного возврата USDT неизвестна")), "{t:?}");
        }
        {
            // Вывод USDT: с bingx — 1, с poloniex — 2.
            let mut all = s.core.inner.networks.write().unwrap();
            for (x, fee) in [("bingx", "1"), ("poloniex", "2")] {
                let rows = std::sync::Arc::make_mut(all.get_mut(&v(x)).unwrap());
                let mut n = rows[0].clone();
                (n.asset.ticker, n.asset.contract, n.network) = ("USDT".into(), None, "BEP20".into());
                (n.withdraw_enabled, n.withdraw_fee, n.withdraw_fee_pct, n.withdraw_min, n.withdraw_max) = (true, Some(d(fee)), None, Some(d("5")), None);
                rows.push(n);
            }
        }
        let mut seen = vec![];
        for (what, before) in [("прежних продаж нет", None), ("прежняя на bingx", Some("bingx")), ("прежняя на poloniex", Some("poloniex"))] {
            let mut x = deal("770-V1", LEFT, "250");
            if let Some(at) = before {
                x = tail();
                x.sells[0].request.venue = v(at);
            }
            let (whole, _) = value(&s.core, &x).await.unwrap();
            let mut g = arb::core::deal_group::DealGroup::new("770-V0");
            g.left = true;
            x.group = Some(Box::new(g));
            let (left, _) = value(&s.core, &x).await.unwrap();
            seen.push(whole - left);
            t.push(format!("{what}: {whole}, с возвратом {left}"));
        }
        assert_eq!(seen, [d("1"), d("1"), d("3")]);
        same("sale_return", &t);
    });
}

/// Биржа показывает две строки стакана и глубже не отдаёт: алерт человеку называет, что видно, а не убыток «остальное стоит 0».
#[test]
fn single_currency_unseen() {
    alone(async {
        let s = stand("770-unseen", levels(&[("0.0080", "10000"), ("0.0070", "5000"), ("0.0060", "100000")])).await;
        s.bingx.0.deep.set(2, &[]);
        *s.bingx.0.coin.lock().unwrap() = d(LEFT);
        let x = deal("770-W1", LEFT, "250");
        ledger::save(&s.core, &x).await;
        arb::core::stuck::handle_as_is(&s.core, x, arb::core::stuck_reason::StuckReason::Unprofitable).await;
        let why: Vec<String> = s.core.inner.alerts.lock().unwrap().values().filter_map(|(a, _)| a.reason.clone()).collect();
        assert!(why.len() == 1 && why[0].contains("остальное неизвестно — убыток всей сделки не посчитать, он не больше"), "{why:?} {:#?}", s.lines("770-W1"));
        assert!(s.orders().is_empty());
        same("unseen", &[why, vec!["ордеров нет".into()]].concat());
    });
}

/// Остаток DEX после продажи: дешевле газа, меньше единицы входа, выручка меньше единицы выхода — пыль; обычный — нет.
#[test]
fn single_currency_dust_dex() {
    alone(async {
        use multicur_guard_common::buyer::{Buyer, Till};
        let mut t = vec![];
        // Монета BNB на стенде стоит столько же, сколько DEOD: 0,9 BNB — около 0,007, остаток 0,5 — 0,005.
        for (n, what, gas, out, sold) in [("1", "дешевле газа", "0.9", "5", "8999.5"), ("2", "выручка меньше единицы", "0", "0.0000000000000000001", "8999.5"),
            ("3", "остаток меньше единицы", "0", "5", "8999.9999999999999999999"), ("4", "обычный", "0.001", "5", "8500")]
        {
            let d1 = desk(&format!("dust-{n}")).await;
            let (s, id) = (&d1.r.s, format!("770-U{n}"));
            *s.dex.0.bids.lock().unwrap() = level("0.0100", "1000000");
            *s.dex.0.coin.lock().unwrap() = d("9000");
            s.dex.0.replies.lock().unwrap().push_back(Reply::Upto(sold));
            let leg = RouteLeg { share: d("1"), expected_out: d(out), hops: vec![RouteHop { fee_mode: None, family: "pancakeswap_v2".into(), kind: PoolKind::V2, pool: PoolRef::Contract(asset().contract.unwrap()) }] };
            let route = DexRoute { mode: RouteMode::Direct, legs: vec![leg], block: 10, gas_units: 0, executable: true, exec_note: None };
            let tx = ChainTx { hash: alloy_primitives::B256::repeat_byte(9), nonce: 1, channels: vec![], method: SendMethod::Single, outcome: TxOutcome::Included, block: Some(10),
                gas_used: None, gas_bnb: None, tip_bnb: None, cancel_hash: None, cancel_gas_bnb: None, approve_gas_bnb: None, tip_hash: None, tip_gas_bnb: None };
            let paid = !d(gas).is_zero();
            let costs = paid.then(|| Cost::new(CostKind::Gas, d(gas), "BNB", false)).into_iter().collect();
            let fees = paid.then(|| Fee { asset: "BNB".into(), amount: d(gas), usd: None, protocol: false }).into_iter().collect();
            let till = Till { plan: Some((route, costs)).into(), mined: Some((tx, fees)).into(), ..Till::default() };
            let lane = exec_range_common::lane::Lane { shop: s.dex.clone(), way: d1.r.way.clone() };
            s.core.inner.deps.gw.register(std::sync::Arc::new(Buyer { lane, till: std::sync::Arc::new(till) })).await;
            let mut x = deal(&id, "9000", "70");
            (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bingx"), v("bsc_dex"), v("bsc_dex"));
            ledger::save(&s.core, &x).await;
            sell_or_stuck(&s.core, x).await;
            let x = s.saved(&id);
            let dust: Vec<_> = s.lines(&id).into_iter().filter(|l| l.contains("пыль")).collect();
            assert_eq!(dust.len(), usize::from(n != "4"), "{what}: {:#?}", s.lines(&id));
            t.push(format!("{what}: пыль {}, ордеров {}, {dust:?}", x.dust, s.dex.0.orders.lock().unwrap().len()));
        }
        same("dust_dex", &t);
    });
}

#[test]
fn single_currency_relay_part() {
    alone(async {
        let (d1, x) = relay("part").await;
        let core = &d1.r.s.core;
        let mut t = vec![format!("здесь {:?}", relay_part::here(core, &x).await)];
        for q in ["100", "12000", "15000", "20000"] {
            t.push(format!("на {q}: {:?}", relay_part::quote_at(core, &x, d(q), true).await));
        }
        same("relay_part", &t);
    });
}

#[test]
fn single_currency_relay_part_target() {
    alone(async {
        let (d1, x) = relay("part-to").await;
        let (core, to, a) = (&d1.r.s.core, v("poloniex"), asset());
        let mut t = vec![];
        for (rows, here) in [(levels(&[("0.0095", "500000")]), None), (levels(&[("0.0095", "9000"), ("0.0090", "4000")]), None),
            (levels(&[("0.0095", "9000")]), Some("15000")), (vec![], None)]
        {
            *d1.r.s.polo.0.bids.lock().unwrap() = rows;
            let f_h = here.map(d);
            t.push(format!("часть {:?}", relay_part_target::eval(core, &x, &to, &a, None, f_h, &arb::core::relay_target::Leg::default()).await));
            t.push(format!("оценка {:?}", relay_part_target::parts(core, &x, &to, &a, None, f_h, &arb::core::relay_target::Leg::default()).await));
        }
        same("relay_part_target", &t);
    });
}

#[test]
fn single_currency_relay_value() {
    alone(async {
        let (d1, x) = relay("value").await;
        let (core, a) = (&d1.r.s.core, asset());
        let mut t = vec![];
        for (to, q) in [("poloniex", "9000"), ("poloniex", LEFT), ("poloniex", "40"), ("bingx", "9000"), ("bingx", LEFT)] {
            t.push(format!("{to} {q}: {:?}", relay_value::value_parts(core, &x.at, &v(to), &a, d(q), None).await));
        }
        same("relay_value", &t);
    });
}

#[test]
fn single_currency_relay_reserve() {
    alone(async {
        let (d1, _) = relay("reserve").await;
        let core = &d1.r.s.core;
        let p = relay_reserve::params_at(core, &v("bingx"), &v("poloniex"), &asset(), chrono::Utc::now());
        // Доля «закрытия» и σ — из ряда стенда: числа не зависят от часов.
        let p = p.map(|mut p| {
            p.sigma = p.sigma.round_dp(12);
            p.keep = p.keep.round_dp(12);
            p
        });
        let mut t = vec![format!("{p:?}")];
        let e = relay_reserve::estimate(d("250"), d("260"), d("0.0095"), Some(d("0.0080")), p.unwrap());
        t.push(format!("{e:?}").chars().take(200).collect());
        t.push(relay_reserve::text(&e));
        t.push(format!("лучше {} {}", relay_reserve::better(Some(d("240")), &e), relay_reserve::better(Some(d("259")), &e)));
        same("relay_reserve", &t);
    });
}

// ---------------------------------------------------------------- расчёт: запись CAKE

/// План на записанном стакане CAKE.
struct Plan(Calc);

impl Plan {
    fn buy_worst_own(&self) -> shim::Own {
        shim::own_worst(&self.0)
    }
}

/// План из записи сделки BELDEX (tests/buy_bound_common).
fn costs_plan() -> Plan {
    Plan(buy_bound_common::calc(&buy_bound_common::beldex(), "BELDEX"))
}

struct Bench {
    core: arb::core::Core,
    rec: Rec,
    cx: DirCtx,
    fz: Frozen,
}

async fn bench(name: &str) -> Bench {
    let dir = std::env::temp_dir().join(format!("arb-770-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = sieve_common::core(&dir).await;
    let rec = Rec::load(&format!("770-{name}")).await;
    let cx = sieve_common::cx(&rec, sieve_common::Way::CexCex, d("0.0005"), d("1"));
    let fz = Frozen {
        a: shim::snap(sieve_common::frozen(&rec, Side::Buy)),
        b: shim::snap(sieve_common::frozen(&rec, Side::Sell)),
        at: chrono::Utc::now(),
        decided: None,
    };
    Bench { core, rec, cx, fz }
}

const SIZES: [&str; 6] = ["0.001", "3", "40", "700", "5000", "90000000"];

impl Bench {
    async fn calc(&self, q: &str) -> Result<Calc, String> {
        costs::evaluate_on(&self.core, &self.cx, d(q), Some(&self.fz)).await.map_err(|e| format!("{e:?}"))
    }
}

#[test]
fn single_currency_costs() {
    alone(async {
        let b = bench("costs").await;
        let mut t = vec![];
        for q in SIZES {
            t.push(b.calc(q).await.map_or_else(|e| e, |c| timeless(&c)));
            for cap in ["1", "100"] {
                let live = arb::core::costs_source::Live { core: &b.core, src: Some(&b.fz) };
                let c = costs::evaluate_capped(&b.cx, d(q), &live, Some(d(cap))).await;
                t.push(format!("бюджет {cap}: {}", c.map_or_else(|e| format!("{e:?}"), |c| c.spend_max.to_string())));
            }
        }
        same("costs", &t);
    });
}

#[test]
fn single_currency_costs_exit() {
    alone(async {
        let b = bench("exit").await;
        let live = arb::core::costs_source::Live { core: &b.core, src: Some(&b.fz) };
        let mut t = vec![];
        for q in SIZES {
            for avg in ["1", "2.2"] {
                t.push(format!("{q} по {avg}: {:?}", costs::held_value(&b.cx, d(q), d(avg), &live).await));
            }
            t.push(b.calc(q).await.map_or_else(|e| e, |c| format!("{} {} {} {}", c.arrive, c.sell_qty, c.sell_avg, c.proceeds)));
        }
        same("costs_exit", &t);
    });
}

#[test]
fn single_currency_costs_quote() {
    alone(async {
        let b = bench("quote").await;
        let (dir, mut t) = (&b.cx.dir, vec![]);
        for (sell, side, at) in [(false, Side::Buy, &dir.buy_on), (true, Side::Sell, &dir.sell_on)] {
            for q in SIZES {
                let got = costs_quote::fetch(&b.core, dir, sell, d(q), Some(&b.fz)).await;
                t.push(got.map_or_else(|e| format!("{e:?}"), |q| timeless(&q)));
                let w = shim::plan_worst(&b.core, at, &dir.asset, side, d(q), d("2"), Some(&b.fz));
                t.push(format!("худшая {w:?}"));
                t.push(format!("пределы {:?}", w.map(|w| costs_quote::order_limits(&at.0, Some(&b.rec.pair), d(q), w))));
            }
        }
        // Без снимка: живой площадки у ядра нет.
        t.push(format!("{:?}", costs_quote::fetch(&b.core, dir, false, d("3"), None).await.map(|q| timeless(&q))));
        t.push(format!("{:?}", costs_quote::fillable(&b.core, dir, true, d("3")).await));
        t.push(format!("{:?}", shim::plan_worst(&b.core, &dir.buy_on, &dir.asset, Side::Buy, d("3"), d("2"), None)));
        same("costs_quote", &t);
    });
}

#[test]
fn single_currency_costs_source() {
    use arb::core::costs_source::{Live, Source};
    alone(async {
        let b = bench("source").await;
        let live = Live { core: &b.core, src: Some(&b.fz) };
        let (dir, mut t) = (&b.cx.dir, vec![]);
        for sell in [false, true] {
            for q in SIZES {
                t.push(live.quote(dir, sell, d(q)).await.map_or_else(|e| format!("{e:?}"), |q| timeless(&q)));
                t.push(format!("исполнимо {:?}", live.fillable(dir, sell, d(q)).await));
                t.push(format!("худшая {:?}", shim::live_worst(&live, dir, sell, d(q), d("2"))));
            }
        }
        for q in ["3", "700"] {
            t.push(format!("вывод {:?}", live.withdraw(&b.cx, d(q)).await));
            t.push(format!("возврат {:?}", live.ret(&b.cx, d(q)).await));
        }
        same("costs_source", &t);
    });
}

#[test]
fn single_currency_costs_types() {
    alone(async {
        let b = bench("types").await;
        let c = b.calc("40").await.unwrap();
        let mut t = vec![timeless(&c), format!("{} {} {}", c.buy_worst, c.spend_max, c.spend_fee), c.pick_note()];
        for cap in ["1", "80", "1000"] {
            t.push(format!("{} {}", c.order_cap(d(cap)), costs_types::order_cap(d(cap), c.spend_max, c.spend_fee)));
        }
        for w in ["1", "2.2", "3"] {
            t.push(costs_types::quote_fee_at_worst(&c.buy_quote, "USDT", d(w)).to_string());
        }
        same("costs_types", &t);
    });
}

// ---------------------------------------------------------------- покупка: стенд bingx → poloniex

/// План предпроверки стенда.
async fn plan(d1: &Desk, fast: Opts) -> Result<(Calc, Vec<String>), String> {
    let core = &d1.r.s.core;
    assert!(d1.known(), "монеты стенда нет в справочнике");
    let r = Box::pin(precheck::run(core, &way(), false, fast, None)).await;
    r.map(|(c, lines, _)| (c, lines))
}

fn shown(r: Result<(Calc, Vec<String>), String>) -> Vec<String> {
    match r {
        Ok((c, lines)) => std::iter::once(timeless(&c)).chain(lines).collect(),
        Err(e) => vec![e],
    }
}

#[test]
fn single_currency_precheck() {
    alone(async {
        let d1 = desk("precheck").await;
        let mut t = shown(plan(&d1, Opts::default()).await);
        let all = Opts { qty: Some(d("7000")), parallel: true, networks_memory: false, balance: None };
        t.extend(shown(plan(&d1, all).await));
        *d1.r.s.polo.0.bids.lock().unwrap() = level("0.0079", "500000");
        d1.market();
        t.extend(shown(plan(&d1, Opts::default()).await));
        same("precheck", &t);
    });
}

#[test]
fn single_currency_precheck_sell() {
    alone(async {
        let d1 = desk("presell").await;
        let core = &d1.r.s.core;
        let (c, _) = plan(&d1, Opts::default()).await.unwrap();
        let mut t = vec![format!("{:?}", precheck_sell::request(core, &way(), &c).map(|r| timeless(&r)))];
        t.push(format!("{:?}", precheck_sell::check(core, &way(), c.clone()).await.map(|c| timeless(&c))));
        let mut much = c;
        much.sell_qty = d("900000000");
        t.push(format!("{:?}", precheck_sell::request(core, &way(), &much).map(|r| timeless(&r))));
        same("precheck_sell", &t);
    });
}

#[test]
fn single_currency_precheck_withdraw() {
    alone(async {
        let d1 = desk("hold").await;
        let core = &d1.r.s.core;
        let (c, _) = plan(&d1, Opts::default()).await.unwrap();
        let mut t = vec![format!("удержаний нет {:?}", precheck_withdraw::check(core, &way(), &c).await)];
        for (asset, amount) in [("USDT", "100"), ("USDT", "450"), (COIN, "1000"), (COIN, "60000")] {
            let item = HoldItem { asset: asset.into(), amount: d(amount), reason: "составлено".into() };
            *d1.till.hold.lock().unwrap() = Some(WithdrawHold::of(vec![item]));
            t.push(format!("{asset} {amount}: {:?}", precheck_withdraw::check(core, &way(), &c).await));
        }
        same("precheck_withdraw", &t);
    });
}

/// Подсказка объёма (precheck.fast_recalc): снимок рынка направления биржа ↔ DEX берётся до и после расчёта.
#[test]
fn single_currency_precheck_hint() {
    alone(async {
        let d1 = desk("hint").await;
        d1.r.s.set("precheck.fast_recalc", None, serde_json::json!(true)).await;
        let mut t = vec![];
        for q in ["7000", "11000", "1"] {
            let fast = Opts { qty: Some(d(q)), ..Opts::default() };
            t.extend(shown(plan(&d1, fast).await));
        }
        // Продажа на DEX: направление биржа ↔ DEX, для которого подсказка и заведена.
        *d1.r.s.dex.0.bids.lock().unwrap() = level("0.0095", "1000000");
        let mut dex = way();
        dex.sell_on = v("bsc_dex");
        d1.r.s.coins(true, &["bingx", "bsc_dex"]);
        // Первый расчёт запоминает точки кривой, второй — на том же объёме — берёт подсказку, третий — на просевшем стакане.
        let ask = async |fast: Opts| Box::pin(precheck::run(&d1.r.s.core, &dex, false, fast, None)).await.map(|(c, l, _)| (c, l));
        let first = ask(Opts::default()).await;
        let qty = first.as_ref().map_or(d("7000"), |x| x.0.qty);
        t.extend(shown(first));
        t.extend(shown(ask(Opts { qty: Some(qty), ..Opts::default() }).await));
        *d1.till.asks.lock().unwrap() = levels(&[("0.0081", "500000")]);
        d1.market();
        t.extend(shown(ask(Opts { qty: Some(qty), ..Opts::default() }).await));
        same("precheck_hint", &t);
    });
}

#[test]
fn single_currency_price_band() {
    alone(async {
        let d1 = desk("band").await;
        let core = &d1.r.s.core;
        let mut t = vec![];
        for (max, note) in [(None, ""), (Some("0.00805"), "узкий"), (Some("0.0090"), "широкий")] {
            *d1.till.band.lock().unwrap() = max.map(|m| PriceBand { buy_max: Some(d(m)), note: note.into(), ..PriceBand::default() });
            let mut b = price_band::read(core, &way()).await;
            t.push(format!("{:?} {:?} {:?}", b.a, b.b, b.lines));
            let cx = price_band::context(core, &way(), &mut b);
            t.push(format!("в контексте {:?}", cx.map(|c| (c.band_a.clone(), c.band_b.clone()))));
            t.extend(shown(plan(&d1, Opts::default()).await));
        }
        same("price_band", &t);
    });
}

/// Сделка целиком: предпроверка, лимит покупки из плана, перевод, продажа.
#[test]
fn single_currency_executor() {
    alone(async {
        let mut t = vec![];
        for (name, drift) in [("run", false), ("run-drift", true)] {
            let d1 = desk(name).await;
            let core = &d1.r.s.core;
            let (c, _) = plan(&d1, Opts::default()).await.unwrap();
            if drift {
                *d1.till.usdt.lock().unwrap() = d("40");
            }
            let started = executor::accepted(core, c).await;
            t.push(format!("старт {}", matches!(started, executor::Start::Started)));
            let mut id = None;
            for _ in 0..500 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let all = core.deals();
                if let Some(x) = all.iter().find(|x| matches!(x.step, arb::core::deal::Step::Closed | arb::core::deal::Step::WaitingHuman)) {
                    id = Some(x.id.clone());
                    break;
                }
            }
            let buys = d1.till.buys.lock().unwrap().iter().map(timeless).collect::<Vec<_>>();
            t.extend(buys);
            match id {
                Some(id) => t.extend(told(&d1.r.s, &id)),
                None => t.push(format!("не закончилась: {:?}", core.deals().iter().map(|x| (&x.step, x.timeline.last().map(|l| &l.1))).collect::<Vec<_>>())),
            }
        }
        same("executor", &t);
    });
}

#[test]
fn single_currency_buy_bound_read() {
    alone(async {
        let s = stand("770-bound", level("0.0121", "200000")).await;
        for (name, val) in [("money.min_profit_usd", "0.1"), ("money.min_profit_pct", "0.1")] {
            s.set(name, None, serde_json::json!(val)).await;
        }
        let rules = arb::gateway::events::SpotPairState { ticker: "BELDEX".into(), ..pair(None) };
        let ev = shim::pairs(v("bingx"), vec!["BELDEX".into()], vec![rules]);
        s.core.inner.market.write().unwrap().apply(ev);
        let mut t = vec![];
        for (at, bound) in [("bingx", None), ("bsc_dex", None), ("bsc_dex", Some("1.2"))] {
            let mut c = costs_plan().0;
            c.direction.buy_on = v(at);
            if let Some(b) = bound {
                s.set("exec.dex_buy_bound_max_pct", Some("bsc_dex"), serde_json::json!(b)).await;
            }
            let mut x = deal("770-B1", "1", "1");
            x.direction = c.direction.clone();
            for free in [None, Some(d("20")), Some(d("500"))] {
                let o = buy_bound_read::order(&s.core, &x, &c, d("100"), free);
                t.push(o.map_or_else(|e| e, |o| format!("худшая {:?} признак {} {:?}", o.worst, o.mark.is_some(), o.notes)));
            }
        }
        same("buy_bound_read", &t);
    });
}

#[test]
fn single_currency_subscribe() {
    use arb::gateway::contract::VenueKind;
    alone(async {
        let d1 = desk("subs").await;
        let core = &d1.r.s.core;
        let mut t = vec![];
        for on in [vec![(v("bingx"), VenueKind::Cex), (v("poloniex"), VenueKind::Cex), (v("bsc_dex"), VenueKind::Dex)], vec![(v("poloniex"), VenueKind::Cex)]] {
            arb::core::subscribe::sync(core, &on).await;
            // Подписка идёт фоном, и пересборка справочника стенда её повторяет: важны списки, а не сколько раз.
            t.push(String::new());
            for _ in 0..250 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let subs: std::collections::BTreeSet<_> = d1.till.subs.lock().unwrap().iter().cloned().collect();
                *t.last_mut().unwrap() = format!("подписки bingx {subs:?}");
                if subs.len() >= t.len() {
                    break;
                }
            }
        }
        same("subscribe", &t);
    });
}

/// Кнопки после остановки по коридору цены: «Лучшая цена», «Продать по рынку», «Да» при худшем стакане; то же у «Балансов». Файл не под
/// сторожем 521, но его ответы читает человек.
#[test]
fn single_currency_sell_band_cmd() {
    alone(async {
        use arb::core::{sell_band, sell_band_cmd};
        let (d1, x) = relay("band-cmd").await;
        let core = &d1.r.s.core;
        d1.r.s.set("notify.dialog_ttl_s", None, json!(600)).await;
        d1.r.s.set("manual.market_loss_slack_pp", None, json!("1")).await;
        *d1.till.band.lock().unwrap() = Some(PriceBand { sell_min: Some(d("0.0075")), note: "составлено".into(), ..PriceBand::default() });
        let mut t = vec![];
        let bal = sell_band::balance_key(&x.at, "", COIN);
        for (key, deal) in [("770-P1", Some(&x)), (bal.as_str(), None)] {
            *d1.r.s.bingx.0.bids.lock().unwrap() = levels(&[("0.0080", "10000"), ("0.0070", "5000")]);
            let origin = ManualAction::SellHalted { deal_id: key.into(), net: None };
            t.push(format!("{:?}", sell_band::check(core, key, (&x.at, x.held_asset(), d("14000")), &origin, deal).await));
            t.push(format!("{:?}", sell_band_cmd::command(core, &ManualAction::SellBandBest { key: key.into() }, "тест").await));
            t.push(format!("{:?}", sell_band_cmd::command(core, &ManualAction::SellBandMarket { key: key.into() }, "тест").await));
            *d1.r.s.bingx.0.bids.lock().unwrap() = levels(&[("0.0080", "1000"), ("0.0070", "20000")]);
            t.push(format!("{:?}", sell_band_cmd::command(core, &ManualAction::SellBandConfirm { key: key.into() }, "тест").await));
        }
        assert!(t[2].contains("убыток сделки") && t[3].contains("Убыток ухудшился") && t[6].contains("ниже лучшей цены"), "{t:#?}");
        assert!(d1.r.s.orders().is_empty(), "ордера нет");
        same("sell_band_cmd", &t);
    });
}

// ---------------------------------------------------------------- адаптер bsc_dex

/// venues/bsc_dex/venue.rs trade_logs: у заявки по показной цене — подписанная котировка на ту же пару и сторону.
#[test]
fn single_currency_venue_trade_logs() {
    alone(async {
        let mut t = vec![];
        let req = deal("770-D1", "10", "1").buy.unwrap().request;
        for account in [None, Some("w")] {
            let x = dex::dex(&format!("dex-{}", account.is_some()), account).await;
            for side in [Side::Buy, Side::Sell] {
                for mode in [None, Some(RouteMode::RfqIndicative), Some(RouteMode::OrderbookIndicative), Some(RouteMode::Direct)] {
                    let req = TradeRequest { side, ..req.clone() };
                    t.push(format!("{account:?} {side:?} {mode:?}: {}", dex::order(&x, req, mode).await));
                }
            }
        }
        same("venue_trade_logs", &t);
    });
}
