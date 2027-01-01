//! Файл: tests/multicur_sell_instead_770.rs
//! Что проверяет: решение 770, П7.2, часть 3 — план сделки велит продать на DEX за валюту возврата R (USDC), а это не выходит: продажа за валюту сети D (USDT), когда она выгоднее вместе
//! с возвратом; память отказа у каждой валюты своя; обычная продажа спрашивает у DEX столько же, сколько сделка в одной валюте (sell_for.rs).
//! Проверка механизма, не запись: цены, K и отказы составлены (tests/multicur_sell_common). Ожидаемые числа посчитаны от руки.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,multicur_sell}_common, arb::core.

mod deod_661_common;
mod multicur_sell_common;

use std::time::Duration;

use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::{Back, Goes, planned, sold_at};
use arb::core::deal_group::DealGroup;
use arb::core::types::*;
use arb::core::{ledger, trade_ops};
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use chrono::Utc;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use multicur_sell_common::*;
use serde_json::json;

const QTY: &str = "9000";

/// DEX платит за монету `usdc` USDC (K 0,5) или `usdt` USDT.
async fn desk(name: &str, usdt: &str, usdc: &str) -> Two {
    let t = two(name, level(usdt, "500000"), level(usdc, "500000"), "0.5", QTY).await;
    *t.s.dex.0.coin.lock().unwrap() = d(QTY);
    t
}

/// Сделка bingx → DEX с планом продать за USDC: вложено 70, потрачено 18 — в плюсе от 88.
fn gain(id: &str) -> Deal {
    on_dex(listed(deal(id, QTY, "70"), BASE, "USDT", "0.5"))
}

fn price(t: &Two, usdt: Option<&str>, usdc: Option<&str>) {
    for (shop, p) in [(&t.dex.main, usdt), (&t.dex.second, usdc)] {
        if let Some(p) = p {
            *shop.0.bids.lock().unwrap() = level(p, "500000");
        }
    }
    let _ = t.s.core.inner.coin_ticks.send(asset());
}

fn fail(t: &Two, cur: &str, all: &[ErrorCode]) {
    t.dex.fail.lock().unwrap().insert(cur.into(), all.iter().copied().collect());
}

/// Ордера: за USDC и за USDT.
fn orders(t: &Two) -> (usize, usize) {
    (t.dex.second.0.orders.lock().unwrap().len(), t.dex.main.0.orders.lock().unwrap().len())
}

fn asked(t: &Two) -> (usize, usize) {
    let all = std::mem::take(&mut *t.dex.asked.lock().unwrap());
    let n = |cur: &str| all.iter().filter(|x| *x == cur).count();
    (n("USDC"), n("USDT"))
}

/// Продажа отдельной задачей: она может ждать цены.
fn start(t: &Two, x: &Deal) -> tokio::task::JoinHandle<()> {
    let (core, x) = (t.s.core.clone(), x.clone());
    tokio::spawn(async move {
        ledger::save(&core, &x).await;
        arb::core::sell::sell_or_stuck(&core, x).await;
    })
}

async fn until(what: &str, t: &Two, ok: impl Fn() -> bool) {
    for _ in 0..1000 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("не дождались: {what}; ордера {:?}, {:#?}", orders(t), t.s.core.deals().iter().map(|x| x.timeline.clone()).collect::<Vec<_>>());
}

/// Ничего не двигается: за это время лишний ордер успел бы уйти.
async fn a_while() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

/// Обычная продажа: D не спрашивают ни разу, а за R — столько же вопросов, сколько у сделки с продажей за валюту сети.
#[test]
fn usual_sale_asks_as_before() {
    alone(async {
        let t = desk("in-usual", "0.0100", "0.0202").await;
        t.sell(&gain("U1")).await;
        assert_eq!(orders(&t), (1, 0));
        let (r, d_) = asked(&t);
        let t = desk("in-usual-net", "0.0100", "0.0202").await;
        let mut x = gain("U2");
        (x.cash.as_mut().unwrap().dex_out, x.cash.as_mut().unwrap().sell) = (None, "USDT".into());
        t.sell(&x).await;
        assert_eq!(orders(&t), (0, 1));
        let (none, same) = asked(&t);
        assert_eq!((none, d_), (0, 0));
        assert!(r > 0 && r == same, "за R {r}, за валюту сети {same}");
    });
}

/// Пути, глубины или курса за R нет — продажа за D, с причиной в хронологии; выручка — в валюте сети: 9000 × 0,0100 = 90. Нет обоих — в отказе обе причины. Общий сбой — D не спрашивают.
#[test]
fn no_way_for_the_return_currency() {
    alone(async {
        for shallow in [false, true] {
            let t = desk(&format!("in-no-way-{shallow}"), "0.0100", "0.0202").await;
            if shallow {
                *t.dex.second.0.bids.lock().unwrap() = level("0.0202", "100");
            } else {
                t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            }
            t.sell(&gain("N1")).await;
            let (x, lines) = (t.s.saved("N1"), t.s.lines("N1"));
            assert_eq!((orders(&t), x.proceeds), ((0, 1), d("90")), "{lines:#?}");
            assert!(lines.iter().any(|l| l.contains("Продажа за USDT, а не за USDC, как в плане: за USDC не продать: ")), "{lines:#?}");
            let req = t.dex.main.0.orders.lock().unwrap()[0].0.clone();
            assert_eq!((req.cash, req.worst_price.get()), (BASE, d("0.009900")), "цена с допуском 1 % — в USDT");
        }
        let t = desk("in-neither", "0.0100", "0.0202").await;
        t.dex.no.lock().unwrap().extend([("USDC".to_string(), ErrorCode::NoRoute), ("USDT".to_string(), ErrorCode::NoRoute)]);
        let e = trade_ops::deal_quote(&t.s.core, &gain("N2")).await.err().unwrap();
        assert!(e.message.matches("составлено: котировки нет").count() == 2 && e.message.contains("; за USDT: "), "{}", e.message);
        asked(&t);
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::Timeout);
        assert!(trade_ops::deal_quote(&t.s.core, &gain("N3")).await.is_err());
        assert_eq!(asked(&t), (1, 0), "узел не ответил: за D он не ответил бы так же");
    });
}

/// D не проходит порог, а за R продать нельзя: 9000 × 0,0096 = 86,4 при пороге 88 — ордера нет. То же, когда порог не проходит она с обменом дома: 88,056 − 0,61 = 87,44 (174,8 USDC по
/// 0,503 с комиссией 0,1 % — 88,0123 USDT, это 87,4 в валюте сети). Без обмена дома те же 88,056 проходят.
#[test]
fn net_money_passes_the_same_threshold() {
    alone(async {
        for (n, usdt, swap, sold) in [("T1", "0.0096", None, 0), ("T2", "0.009784", Some("0.503"), 0), ("T3", "0.009784", None, 1)] {
            let t = desk(&format!("in-threshold-{n}"), usdt, "0.0202").await;
            t.s.set("stuck.relay_max_loss_pct", None, json!("0")).await;
            t.s.settled().await;
            let mut x = gain(n);
            if let Some(ask) = swap {
                home(&t, &mut x, ask).await;
            }
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            let value = trade_ops::deal_quote(&t.s.core, &x).await.unwrap().0;
            assert_eq!(value.round_dp(4), d(match n { "T1" => "86.4", "T2" => "87.4437", _ => "88.056" }), "{n}");
            let job = start(&t, &x);
            a_while().await;
            job.abort();
            assert_eq!(orders(&t), (0, sold), "{n}: {:#?}", t.s.lines(n));
        }
    });
}

/// Продажа отдельной сделки группы за валюту сети: обмен дома вычтен один раз — 91,08 − 0,6333 = 90,4467, как и у обычной.
#[test]
fn swap_at_home_is_counted_once() {
    alone(async {
        for left in [false, true] {
            let t = desk(&format!("in-once-{left}"), "0.01012", "0.0202").await;
            let mut x = gain("O1");
            home(&t, &mut x, "0.503").await;
            if left {
                x.group = Some(Box::new(DealGroup { left: true, ..DealGroup::new("O1") }));
            }
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            let (value, _) = arb::core::sell_turn_fresh::value(&t.s.core, &x).await.unwrap();
            assert_eq!(value.round_dp(4), d("90.4467"), "отдельная: {left}");
        }
    });
}

/// Ордер за R отклонён по цене, а она стоит: D проходит порог (90 при 88) — продажа за D сразу, хотя R дороже (90,9). Не проходит (86,4) — ждут другой цены R.
#[test]
fn refused_price_gives_way_only_to_money_above_the_threshold() {
    alone(async {
        let t = desk("in-price", "0.0100", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        t.sell(&gain("P1")).await;
        let lines = t.s.lines("P1");
        assert_eq!((orders(&t), t.s.saved("P1").proceeds), ((1, 1), d("90")), "{lines:#?}");
        let want = "как в плане: ордер за USDC отклонён по этой цене, а 90 порог проходит; затраты возврата сейчас не посчитать, решали по выручке";
        assert!(lines.iter().any(|l| l.contains(want)), "{lines:#?}");
        let t = desk("in-price-low", "0.0096", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        let job = start(&t, &gain("P2"));
        until("отказ", &t, || orders(&t).0 == 1).await;
        for _ in 0..10 {
            price(&t, None, None);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(orders(&t), (1, 0), "цена та же — повтор ждёт");
        price(&t, None, Some("0.0201"));
        until("за R", &t, || orders(&t) == (2, 0)).await;
        job.await.unwrap();
        assert_eq!(t.s.saved("P2").proceeds, d("90.45"));
    });
}

/// После отказа R узел за неё не отвечает: это сбой, а не отказ валюты, — за D не продают, хотя она и прошла бы порог. Ответил — продажа по новой цене R.
#[test]
fn silent_node_is_not_a_reason_to_sell_for_net_money() {
    alone(async {
        let t = desk("in-silent", "0.0096", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        let job = start(&t, &gain("S1"));
        until("отказ", &t, || orders(&t).0 == 1).await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::Timeout);
        price(&t, Some("0.0100"), Some("0.0201"));
        a_while().await;
        assert_eq!(orders(&t), (1, 0), "{:#?}", t.s.lines("S1"));
        t.dex.no.lock().unwrap().clear();
        price(&t, None, None);
        until("за R", &t, || orders(&t) == (2, 0)).await;
        job.await.unwrap();
    });
}

/// Отказ R, за ним отказ D — без новой цены ордеров больше нет, сколько бы тиков ни пришло (урок ETH 04.12). Новая цена D — один ордер.
#[test]
fn refusals_do_not_alternate() {
    alone(async {
        let t = desk("in-cycle", "0.0100", "0.0198").await;
        for cur in ["USDC", "USDT"] {
            fail(&t, cur, &[ErrorCode::QuoteMismatch; 20]);
        }
        let job = start(&t, &gain("C1"));
        until("оба отказа", &t, || orders(&t) == (1, 1)).await;
        for _ in 0..20 {
            price(&t, None, None);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(orders(&t), (1, 1), "та же цена — ни за R, ни за D");
        t.dex.fail.lock().unwrap().clear();
        price(&t, Some("0.0101"), None);
        until("новая цена D", &t, || orders(&t) == (1, 2)).await;
        job.await.unwrap();
        assert_eq!(t.s.saved("C1").proceeds, d("90.9"));
    });
}

/// R отклонили по цене, D — проба откатилась: пока цены те же, ордеров нет. Сменилась цена R — пробуют её.
#[test]
fn price_refusal_is_remembered_after_a_broken_route() {
    alone(async {
        let t = desk("in-mixed", "0.0100", "0.0198").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        fail(&t, "USDT", &[ErrorCode::SwapReverted]);
        let job = start(&t, &gain("M1"));
        until("оба отказа", &t, || orders(&t) == (1, 1)).await;
        for _ in 0..10 {
            price(&t, None, None);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(orders(&t), (1, 1), "{:#?}", t.s.lines("M1"));
        price(&t, None, Some("0.0199"));
        until("за R", &t, || orders(&t) == (2, 1)).await;
        job.await.unwrap();
    });
}

/// Маршрут за R не исполняется (проба откатилась): D — сразу, хотя R дороже и даже если её цена за это время сдвинулась. Откатилась и D — дальше решает счётчик повторов (2), а не круг R — D.
#[test]
fn broken_route_gives_way_at_once() {
    alone(async {
        for moved in [false, true] {
            let t = desk(&format!("in-broken-{moved}"), "0.0100", "0.0202").await;
            fail(&t, "USDC", &[ErrorCode::SwapReverted; 20]);
            if moved {
                t.dex.second.0.after_order.lock().unwrap().push_back(level("0.02021", "500000"));
            }
            t.sell(&gain("B1")).await;
            let lines = t.s.lines("B1");
            assert_eq!((orders(&t), t.s.saved("B1").proceeds), ((1, 1), d("90")), "{lines:#?}");
            assert!(lines.iter().any(|l| l.contains("как в плане: ордер за USDC не исполнился")), "{lines:#?}");
        }
        let t = desk("in-broken-both", "0.0100", "0.0202").await;
        for cur in ["USDC", "USDT"] {
            fail(&t, cur, &[ErrorCode::SwapReverted; 20]);
        }
        tokio::time::timeout(Duration::from_secs(20), t.sell(&gain("B2"))).await.expect("повторы кончились");
        let (r, d_) = orders(&t);
        assert!(d_ == 1 && r + d_ <= 4, "{r} и {d_}: {:#?}", t.s.lines("B2"));
    });
}

/// R нет в промежуточных монетах сети: площадка отвечает «не настроено» — дело в самой R, сделка не останавливается: 90 за USDT. Человеку в итог кнопки — валюта и цена.
#[test]
fn currency_out_of_the_list_does_not_stop_the_sale() {
    alone(async {
        for button in [false, true] {
            let t = desk(&format!("in-list-{button}"), "0.0100", "0.0202").await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NotConfigured);
            let x = gain("Q1");
            if button {
                ledger::save(&t.s.core, &x).await;
                arb::core::sell::market(&t.s.core, x, arb::core::sell::BUTTON).await;
            } else {
                t.sell(&x).await;
            }
            let x = t.s.saved("Q1");
            assert_eq!((orders(&t), x.proceeds, x.step), ((0, 1), d("90"), Step::Closed), "{:#?}", t.s.lines("Q1"));
            let log = t.s.core.inner.deps.journal.list(1000, None).await.unwrap();
            let told = log.iter().any(|r| r.message.contains("продано за USDT, а не за USDC, как в плане: цена 0.01 USDT"));
            assert_eq!(told, button, "{:#?}", log.iter().map(|r| &r.message).collect::<Vec<_>>());
        }
    });
}

/// Исход ордера за R неизвестен — второй продажи нет. Каналы не приняли транзакцию — дело не в валюте: за D не спрашивают.
#[test]
fn unknown_outcome_and_dead_channels_are_not_refusals() {
    alone(async {
        let t = desk("in-lost", "0.0100", "0.0202").await;
        t.dex.second.0.replies.lock().unwrap().push_back(Reply::Lost);
        t.sell(&gain("L1")).await;
        assert_eq!((orders(&t), asked(&t).1, t.s.saved("L1").step), ((1, 0), 0, Step::Halted));
        let t = desk("in-channels", "0.0100", "0.0190").await;
        fail(&t, "USDC", &[ErrorCode::ChannelRejected; 20]);
        // 85,5 меньше 88, а за USDT было бы 90: соблазн есть.
        let mut x = gain("L2");
        x.invested = d("60");
        t.sell(&x).await;
        assert_eq!((orders(&t).1, asked(&t).1), (0, 0), "{:#?}", t.s.lines("L2"));
    });
}

/// Возврат домой: биржа покупки принимает обе валюты, нужна ей USDC; USDT там меняется на USDC по `ask`.
async fn home(t: &Two, x: &mut Deal, ask: &str) {
    let core = &t.s.core;
    for (key, at, val) in [
        ("dex.intermediate_tokens", "bsc_dex", json!([token().contract.unwrap().to_string()])),
        ("dex.intermediate_enabled", "bsc_dex", json!(true)),
        ("venue.bsc_network", "bingx", json!("BEP20")),
        ("venue.book_stale_ms", "bingx", json!(60_000)),
    ] {
        t.s.set(key, Some(at), val).await;
    }
    t.s.set("usdt_return.mode", None, json!("per_trade")).await;
    t.s.settled().await;
    // Адрес USDT сети — не адрес монеты.
    let usdt = alloy_primitives::Address::repeat_byte(0xdd);
    *core.inner.usdt.write().unwrap() = Ok(usdt);
    core.inner.cash_addr.write().unwrap().insert((None, "USDC".into()), token().contract.unwrap());
    {
        let mut nets = core.inner.networks.write().unwrap();
        let rows = std::sync::Arc::make_mut(nets.get_mut(&v("bingx")).unwrap());
        let coin = rows[0].clone();
        for (ticker, contract) in [("USDT", usdt), ("USDC", token().contract.unwrap())] {
            let asset = Asset { chain: None, ticker: ticker.into(), contract: Some(contract) };
            rows.push(CoinNetworkInfo { asset, withdraw_fee: Some(d("1")), withdraw_min: Some(d("1")), updated_at: Utc::now(), ..coin.clone() });
        }
    }
    *t.at.swap.lock().unwrap() = Some(d(ask));
    let asset = Asset { chain: None, ticker: "USDC".into(), contract: None };
    let rules = arb::gateway::events::SpotPairState { ticker: "USDC".into(), step_size: d("0.1"), ..pair(None) };
    let mut m = core.inner.market.write().unwrap();
    m.apply(MarketEvent::SpotPairs { venue: v("bingx"), tickers: vec!["USDC".into()], pairs: vec![rules], loaded_at: Utc::now(), cut: vec![] });
    let level = |p| vec![PriceLevel { price: p, qty: d("1000000") }];
    m.apply(MarketEvent::Book(OrderBook { venue: v("bingx"), asset, bids: level(d("0.4")), asks: level(d(ask)), exchange_time: None, received_at: Utc::now(), cash: Cash::Base }));
    drop(m);
    let cash = x.cash.as_mut().unwrap();
    (cash.buy, cash.goes) = ("USDC".into(), Some(Goes::Route));
    cash.back = Some(Back { cur: "USDC".into(), asset: token(), net: "BEP20".into(), before: None, after: None });
}

/// R отклонили по цене, и цена сменилась на 0,02021 — 90,945; D на продаже дороже: 9000 × 0,01012 = 91,08. Дома её надо менять на USDC: по 0,503 с комиссией 0,1 % это стоит 0,6333 — выгоднее
/// R; по 0,5 — 0,0910, останется 90,989 — выгоднее D, и выручка едет маршрутом с обменом дома. План сделки при этом цел.
#[test]
fn sales_are_compared_after_the_return() {
    alone(async {
        for (n, ask, net) in [("H1", "0.503", false), ("H2", "0.5", true)] {
            let t = desk(&format!("in-home-{n}"), "0.01012", "0.0202").await;
            let mut x = gain(n);
            home(&t, &mut x, ask).await;
            fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
            t.dex.second.0.after_order.lock().unwrap().push_back(level("0.02021", "500000"));
            t.sell(&x).await;
            let (x, lines) = (t.s.saved(n), t.s.lines(n));
            let cash = x.cash.as_ref().unwrap();
            if !net {
                assert_eq!((orders(&t), cash.ways.len()), ((2, 0), 0), "{lines:#?}");
                continue;
            }
            assert_eq!(orders(&t), (1, 1), "{lines:#?}");
            assert!(lines.iter().any(|l| l.contains("как в плане: с возвратом выйдет 90.989 против 90.945; обмен и путь домой — 0.091")), "{lines:#?}");
            let after = cash.ways.first().and_then(|w| w.back.after.clone()).unwrap_or_else(|| panic!("{lines:#?}"));
            assert_eq!((after.at, after.give.as_str(), after.take.as_str()), (v("bingx"), "USDT", "USDC"));
            assert!(cash.back.as_ref().is_some_and(|b| b.cur == "USDC") && cash.goes == Some(Goes::Route) && cash.dex_out.is_some());
        }
    });
}

/// Дома нужна USDT, а биржа покупки её не принимает. R отклонили по цене: D (91,08) дороже, но домой не уедет — ждут R. Маршрут R не исполняется вовсе — продажа за D, и в хронологии
/// сказано, что домой она сама не уедет.
#[test]
fn money_that_cannot_go_home_is_the_last_choice() {
    alone(async {
        for broken in [false, true] {
            let t = desk(&format!("in-stays-{broken}"), "0.01012", "0.0202").await;
            let mut x = gain("W1");
            home(&t, &mut x, "0.5").await;
            x.cash.as_mut().unwrap().buy = "USDT".into();
            for i in t.s.core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).filter(|i| i.asset.ticker == "USDT") {
                i.deposit_enabled = false;
            }
            fail(&t, "USDC", &[if broken { ErrorCode::SwapReverted } else { ErrorCode::QuoteMismatch }]);
            let job = start(&t, &x);
            until("отказ", &t, || orders(&t).0 == 1).await;
            if !broken {
                a_while().await;
                assert_eq!(orders(&t), (1, 0), "{:#?}", t.s.lines("W1"));
                job.abort();
                continue;
            }
            job.await.unwrap();
            let lines = t.s.lines("W1");
            assert_eq!(orders(&t), (1, 1), "{lines:#?}");
            assert!(lines.iter().any(|l| l.contains("ордер за USDC не исполнился; домой она сама не уедет: ")), "{lines:#?}");
        }
    });
}

/// Память о валютах — только в процессе: в записи сделки её нет, после перезапуска продажа снова по плану.
#[test]
fn record_keeps_the_plan_only() {
    let mut x = gain("K1");
    assert!(matches!(sold_at(&x), Cash::Token(_)));
    x.sale_for.net = true;
    assert_eq!((sold_at(&x), matches!(planned(&x), Cash::Token(_))), (BASE, true));
    // Остаток увезли на биржу, чья пара — USDC: там валюта её пары.
    let mut moved = x.clone();
    (moved.at, moved.direction.buy_cash) = (v("bingx"), usdc());
    assert_eq!(sold_at(&moved), usdc());
    let text = serde_json::to_string(&x).unwrap();
    assert!(!text.contains("sale_for"));
    let back: Deal = serde_json::from_str(&text).unwrap();
    assert_eq!(sold_at(&back), planned(&x));
}
