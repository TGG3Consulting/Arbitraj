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
use arb::core::remeasure::Guard;
use arb::core::types::*;
use arb::core::{ledger, relay_target, trade_ops};
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use arb::settings::value::Scope;
use chrono::Utc;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use multicur_sell_common::*;
use rust_decimal::Decimal;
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

/// То же при сравнении с целью перегона, и после первой части, проданной за валюту сети: путь домой в выручке уже вычтен — второй раз его не вычитают. Заплатят за R — не вычтен.
#[test]
fn way_home_is_counted_once_in_the_relay_choice() {
    alone(async {
        for net in [true, false] {
            let t = desk(&format!("in-back-{net}"), "0.01012", "0.0202").await;
            let mut x = gain("O2");
            home(&t, &mut x, "0.503").await;
            x.sale_for.net = net;
            if net {
                t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            }
            let (value, q) = arb::core::sell_turn_fresh::value(&t.s.core, &x).await.unwrap();
            let paid = relay_target::paid(&x, Some(&q));
            assert_eq!(paid.as_ref().is_some_and(|x| x.cash.is_base()), net);
            let to = (&v("bingx"), &asset());
            let back = relay_target::Back::of(&t.s.core, &x, [to].into_iter(), paid.as_ref());
            assert_ne!(back, relay_target::Back::default());
            let left = back.here(&t.s.core, &x, Some(value), paid.as_ref()).await.unwrap();
            if net {
                assert_eq!((value.round_dp(4), left), (d("90.4467"), value));
            } else {
                assert!(left <= value, "{value} {left}");
            }
            // Какой была новая котировка, не видно: выручка — как есть.
            assert_eq!(relay_target::paid(&x, None), None);
            assert_eq!(back.here(&t.s.core, &x, Some(value), None).await, Some(value));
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

/// После отказа R узел за неё не отвечает — это сбой, а не отказ валюты. D проходит порог — продаётся сразу; не проходит — ждут ответа за R.
#[test]
fn silent_node_gives_way_only_to_money_above_the_threshold() {
    alone(async {
        for (n, usdt, net) in [("S1", "0.0100", true), ("S2", "0.0097", false)] {
            let t = desk(&format!("in-silent-{n}"), "0.0096", "0.0202").await;
            fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
            let job = start(&t, &gain(n));
            until("отказ", &t, || orders(&t).0 == 1).await;
            a_while().await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::Timeout);
            price(&t, Some(usdt), Some("0.0201"));
            if !net {
                a_while().await;
                assert_eq!(orders(&t), (1, 0), "{:#?}", t.s.lines(n));
                t.dex.no.lock().unwrap().clear();
                price(&t, None, None);
            }
            until("продажа", &t, || orders(&t) == if net { (1, 1) } else { (2, 0) }).await;
            job.await.unwrap();
        }
    });
}

/// За R — «не настроено», а за D данные устарели: сделка не останавливается — ждёт, и продаётся, как только за D ответили.
#[test]
fn stale_net_money_does_not_stop_the_sale() {
    alone(async {
        let t = desk("in-stale", "0.0100", "0.0202").await;
        t.s.set("stuck.no_quote_wait_ms", None, json!(60_000)).await;
        t.dex.no.lock().unwrap().extend([("USDC".to_string(), ErrorCode::NotConfigured), ("USDT".to_string(), ErrorCode::StaleData)]);
        let job = start(&t, &gain("D1"));
        a_while().await;
        assert_eq!((orders(&t), t.s.saved("D1").step == Step::Halted), ((0, 0), false), "{:#?}", t.s.lines("D1"));
        t.dex.no.lock().unwrap().remove("USDT");
        price(&t, None, None);
        until("за D", &t, || orders(&t) == (0, 1)).await;
        job.await.unwrap();
    });
}

/// Кнопка порога не знает, но и вторую валюту по любой цене не берёт: ордер за R (90,9) отклонён по цене, худшая его выручка — 89,991. За D 50 не продают: R повторяют до предела, как раньше.
/// За D 90 — продают. То же, когда маршрут R не исполняется: человек соглашался на показанную цену; в отказе сказано, почему не за D.
#[test]
fn button_does_not_sell_for_net_money_at_any_price() {
    alone(async {
        use ErrorCode::{QuoteMismatch, SwapReverted};
        for (n, usdt, code, want) in
            [("A1", "0.005555", QuoteMismatch, (3, 0)), ("A2", "0.00999", QuoteMismatch, (3, 0)), ("A3", "0.0100", QuoteMismatch, (1, 1)), ("A4", "0.005555", SwapReverted, (3, 0)), ("A5", "0.0100", SwapReverted, (1, 1))]
        {
            let t = desk(&format!("in-button-{n}"), usdt, "0.0202").await;
            fail(&t, "USDC", &[code; 20]);
            let x = gain(n);
            ledger::save(&t.s.core, &x).await;
            tokio::time::timeout(Duration::from_secs(20), arb::core::sell::market(&t.s.core, x, arb::core::sell::BUTTON)).await.expect("повторы кончились");
            assert_eq!(orders(&t), want, "{n}: {:#?}", t.s.lines(n));
            if n == "A4" {
                let log = t.s.core.inner.deps.journal.list(1000, None).await.unwrap();
                assert!(log.iter().any(|r| r.message.contains("за USDC маршрут не исполняется, а за USDT сейчас 49.995 — ниже показанного")), "{:#?}", t.s.lines(n));
            }
        }
    });
}

/// Чаевые — от прибыли после пути домой: 91,08 − 0,6333 − 88 = 2,4467, а не 3,08.
#[test]
fn tips_are_counted_after_the_way_home() {
    alone(async {
        let t = desk("in-tips", "0.01012", "0.0202").await;
        let store = &t.s.core.inner.deps.settings;
        store.set("channel.tip_matrix_enabled", Scope::Channel("club48".into()), Some(json!(true)), "тест").await.unwrap();
        for (key, at, val) in [("money.min_profit_usd", None, json!("0.1")), ("money.min_profit_pct", None, json!("0")), ("dex.gas_ticker", Some("bsc_dex"), json!("BNB")), ("feed.stale_after_ms", Some("bsc_dex"), json!(60_000))] {
            t.s.set(key, at, val).await;
        }
        let mut x = gain("J1");
        home(&t, &mut x, "0.503").await;
        let bnb = Asset { chain: None, ticker: "BNB".into(), contract: None };
        let level = |p: &str| vec![PriceLevel { price: d(p), qty: d("1000") }];
        let book = OrderBook { venue: v("bingx"), asset: bnb, bids: level("599"), asks: level("600"), exchange_time: None, received_at: Utc::now(), cash: Cash::Base };
        t.s.core.inner.market.write().unwrap().apply(MarketEvent::Book(book));
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        if tokio::time::timeout(Duration::from_secs(20), t.sell(&x)).await.is_err() {
            panic!("не продано: ордера {:?}, {:#?}", orders(&t), t.s.lines("J1"));
        }
        let tips: Vec<_> = t.dex.tips.lock().unwrap().iter().map(|x| x.map(|x| x.round_dp(4))).collect();
        assert_eq!((orders(&t), tips), ((0, 1), vec![Some(d("2.4467"))]), "{:#?}", t.s.lines("J1"));
    });
}

/// Порог режима, а не входа: продажа при пороге убытка 5 % от вложенных 70 — от 84,5. R отклонена по цене, D 86,4 проходит.
#[test]
fn second_currency_is_judged_by_the_same_sale() {
    alone(async {
        let t = desk("in-mode", "0.0096", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        let x = gain("E1");
        ledger::save(&t.s.core, &x).await;
        let (core, t_) = (t.s.core.clone(), &t);
        let job = tokio::spawn(async move { arb::core::sell::market_guarded(&core, x, "порог убытка", Guard::MaxLoss(d("5"))).await });
        until("за D", t_, || orders(t_) == (1, 1)).await;
        job.await.unwrap();
        assert_eq!(t.s.saved("E1").proceeds, d("86.4"));
    });
}

/// Отдельная сделка группы: порог — без газа продажи. Газ 1,5: граница выхода 89,5, порог 88; D — 90 − 1,5 − 0,09 (обмен дома по 0,5) = 88,41 — проходит.
#[test]
fn threshold_of_a_separate_sale_has_no_gas_in_it() {
    alone(async {
        let t = desk("in-gas", "0.0100", "0.0202").await;
        let mut x = gain("F1");
        home(&t, &mut x, "0.5").await;
        x.group = Some(Box::new(DealGroup { left: true, ..DealGroup::new("F1") }));
        *t.dex.gas.lock().unwrap() = Some(d("1.5"));
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        ledger::save(&t.s.core, &x).await;
        let (core, t_) = (t.s.core.clone(), &t);
        let job = tokio::spawn(async move { arb::core::sell::market_guarded(&core, x, "проверка", arb::core::remeasure::PROFITABLE_OPEN).await });
        until("за D", t_, || orders(t_) == (1, 1)).await;
        job.await.unwrap();
    });
}

/// Граница пере-замера ордера за D — с обменом дома: 88 + 0,6333, а не 88.
#[test]
fn bound_of_the_order_covers_the_way_home() {
    alone(async {
        let t = desk("in-bound", "0.01012", "0.0202").await;
        let mut x = gain("G1");
        home(&t, &mut x, "0.503").await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        t.sell(&x).await;
        let bound = t.dex.main.0.orders.lock().unwrap().first().expect("ордер за USDT").0.remeasure.clone().unwrap();
        assert_eq!(bound.floor.round_dp(4), d("88.6333"));
    });
}

/// R отклонена по цене, за D исполнилось 8000 из 9000. Остаток на 10 прежнему порогу 88 не обязан: продаётся за D, без лишнего ордера за R по отказанной цене.
#[test]
fn rest_is_not_held_by_the_old_threshold() {
    alone(async {
        let t = desk("in-rest", "0.0100", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        t.dex.main.0.replies.lock().unwrap().push_back(Reply::Upto("8000"));
        t.sell(&gain("R1")).await;
        assert_eq!((orders(&t), t.s.saved("R1").proceeds), ((1, 2), d("90")), "{:#?}", t.s.lines("R1"));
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

/// Маршрут за R не исполняется (проба откатилась): D — сразу, хотя R дороже и даже если её цена за это время сдвинулась. Но если D порога не проходит, а цена R другая и проходит — снова R.
/// Откатились обе — дальше решает счётчик повторов (2), а не круг R — D.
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
        let t = desk("in-broken-low", "0.0096", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted]);
        t.dex.second.0.after_order.lock().unwrap().push_back(level("0.02021", "500000"));
        t.sell(&gain("B3")).await;
        assert_eq!((orders(&t), t.s.saved("B3").proceeds), ((2, 0), d("90.945")), "{:#?}", t.s.lines("B3"));
        let t = desk("in-broken-both", "0.0100", "0.0202").await;
        for cur in ["USDC", "USDT"] {
            fail(&t, cur, &[ErrorCode::SwapReverted; 20]);
        }
        tokio::time::timeout(Duration::from_secs(20), t.sell(&gain("B2"))).await.expect("повторы кончились");
        let (r, d_) = orders(&t);
        assert!(d_ == 1 && r + d_ <= 4, "{r} и {d_}: {:#?}", t.s.lines("B2"));
    });
}

/// R нет в промежуточных монетах сети: площадка отвечает «не настроено» — дело в самой R, сделка не останавливается: 90 за USDT. Кнопка без показанной цены за D не продаёт: её отказ показывает D, и
/// продаёт следующее нажатие. Человеку в его итог — валюта и цена.
#[test]
fn currency_out_of_the_list_does_not_stop_the_sale() {
    alone(async {
        for button in [false, true] {
            let t = desk(&format!("in-list-{button}"), "0.0100", "0.0202").await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NotConfigured);
            let x = gain("Q1");
            if button {
                market(&t, x, arb::core::sell::BUTTON).await;
                assert_eq!((orders(&t), t.s.saved("Q1").step), ((0, 0), Step::Halted), "{:#?}", t.s.lines("Q1"));
                let action = button_of(&t, "Q1", false);
                assert!(net(&action).is_some());
                sells(&t, "Q1", action).await;
            } else {
                t.sell(&x).await;
            }
            let x = t.s.saved("Q1");
            assert_eq!((orders(&t), x.proceeds, x.step), ((0, 1), d("90"), Step::Closed), "{:#?}", t.s.lines("Q1"));
            if button {
                // Итог кнопки пишут уже после закрытия сделки.
                until_said(&t, "Выполнено: ").await;
            }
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
    // Ноль — продавцов у самой биржи уже нет, а кадр в памяти ещё прежний.
    let ask = if ask == "0" { "0.5" } else { ask };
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
        // H3 — продавцов обмена нет, путь D не посчитать: выручки не сравнить, R проходит порог — она. H4 — возврат выключен: затрат нет ни у одной, выгоднее D.
        for (n, ask, net) in [("H1", "0.503", false), ("H2", "0.5", true), ("H3", "0", false), ("H4", "0.503", true)] {
            let t = desk(&format!("in-home-{n}"), "0.01012", "0.0202").await;
            let mut x = gain(n);
            home(&t, &mut x, ask).await;
            if n == "H4" {
                x.cash.as_mut().unwrap().goes = Some(Goes::Off);
            }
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
            if n == "H4" {
                assert!(lines.iter().any(|l| l.contains("как в плане: с возвратом выйдет 91.08 против 90.945;")), "{lines:#?}");
                continue;
            }
            assert!(lines.iter().any(|l| l.contains("как в плане: с возвратом выйдет 90.989 против 90.945; обмен и путь домой — 0.091")), "{lines:#?}");
            let after = cash.ways.first().and_then(|w| w.back.after.clone()).unwrap_or_else(|| panic!("{lines:#?}"));
            assert_eq!((after.at, after.give.as_str(), after.take.as_str()), (v("bingx"), "USDT", "USDC"));
            assert!(cash.back.as_ref().is_some_and(|b| b.cur == "USDC") && cash.goes == Some(Goes::Route) && cash.dex_out.is_some());
        }
    });
}

/// Биржа покупки закрыла вход USDC — R домой не уедет, D доедет: продажа за D, хотя она дешевле и R только отклонили по цене.
#[test]
fn return_currency_without_a_way_home_gives_way() {
    alone(async {
        let t = desk("in-shut", "0.0100", "0.0202").await;
        let mut x = gain("V1");
        home(&t, &mut x, "0.5").await;
        for i in t.s.core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).filter(|i| i.asset.ticker == "USDC") {
            i.deposit_enabled = false;
        }
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        t.sell(&x).await;
        let lines = t.s.lines("V1");
        assert_eq!(orders(&t), (1, 1), "{lines:#?}");
        assert!(lines.iter().any(|l| l.contains("как в плане: USDC домой не уедет: ")), "{lines:#?}");
    });
}

/// R отклонили, узел за неё молчит, а D домой не уедет: один сбой — не повод оставить деньги на кошельке. Ждут R.
#[test]
fn silent_node_does_not_leave_money_on_the_wallet() {
    alone(async {
        let t = desk("in-silent-shut", "0.0100", "0.0202").await;
        let mut x = gain("Y1");
        home(&t, &mut x, "0.5").await;
        x.cash.as_mut().unwrap().buy = "USDT".into();
        for i in t.s.core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).filter(|i| i.asset.ticker == "USDT") {
            i.deposit_enabled = false;
        }
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        let job = start(&t, &x);
        until("отказ", &t, || orders(&t).0 == 1).await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::Timeout);
        price(&t, None, Some("0.0201"));
        a_while().await;
        assert_eq!(orders(&t), (1, 0), "{:#?}", t.s.lines("Y1"));
        t.dex.no.lock().unwrap().clear();
        price(&t, None, None);
        until("за R", &t, || orders(&t) == (2, 0)).await;
        job.await.unwrap();
    });
}

/// Кнопка: R 90,9 и D 90 отклонены по цене, и D упала до 50. Предел, записанный отказом R, отказ D не стирает: за 50 не продают.
#[test]
fn refusal_of_net_money_keeps_the_limit_of_the_button() {
    alone(async {
        let t = desk("in-limit", "0.0100", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch; 20]);
        fail(&t, "USDT", &[ErrorCode::QuoteMismatch]);
        t.dex.main.0.after_order.lock().unwrap().push_back(level("0.005555", "500000"));
        let x = gain("Z1");
        ledger::save(&t.s.core, &x).await;
        tokio::time::timeout(Duration::from_secs(20), arb::core::sell::market(&t.s.core, x, arb::core::sell::BUTTON)).await.expect("повторы кончились");
        assert_eq!(orders(&t), (2, 1), "{:#?}", t.s.lines("Z1"));
    });
}

/// То же, но D после отказа подорожала до 90,45 — выше того же предела 89,991: её продают. Забытый предел оставил бы кнопку повторять R.
#[test]
fn limit_outlives_the_refusal_of_net_money() {
    alone(async {
        let t = desk("in-limit-up", "0.0100", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch; 20]);
        fail(&t, "USDT", &[ErrorCode::QuoteMismatch]);
        t.dex.main.0.after_order.lock().unwrap().push_back(level("0.01005", "500000"));
        market(&t, gain("Z2"), arb::core::sell::BUTTON).await;
        assert_eq!((orders(&t), t.s.saved("Z2").proceeds), ((1, 2), d("90.45")), "{:#?}", t.s.lines("Z2"));
    });
}

/// K — 1. R отклонена по цене 0,0100, D 0,0095 ниже порога: ждут. D подорожала до 0,0100 — худшая цена её ордера числом та же, что у отказанного ордера за R, но это другая валюта: ордер за D
/// уходит сразу.
#[test]
fn same_number_in_another_currency_is_a_new_price() {
    alone(async {
        let t = two("in-number", level("0.0095", "500000"), level("0.0100", "500000"), "1", QTY).await;
        *t.s.dex.0.coin.lock().unwrap() = d(QTY);
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch; 20]);
        let job = start(&t, &on_dex(listed(deal("E2", QTY, "70"), BASE, "USDT", "1")));
        until("отказ R", &t, || orders(&t).0 == 1).await;
        a_while().await;
        assert_eq!(orders(&t), (1, 0), "{:#?}", t.s.lines("E2"));
        price(&t, Some("0.0100"), None);
        until("за D", &t, || orders(&t) == (1, 1)).await;
        job.await.unwrap();
        assert_eq!(t.s.saved("E2").proceeds, d("90"));
    });
}

/// Кнопка: биржа покупки закрыла вход USDC, ордер за R отклонён по цене. D 50 — ниже предела: продают за R, и человеку сказано, что выручка останется на кошельке DEX.
#[test]
fn button_says_that_the_money_stays_on_the_wallet() {
    alone(async {
        let t = desk("in-button-shut", "0.005555", "0.0202").await;
        let mut x = gain("X1");
        home(&t, &mut x, "0.5").await;
        for i in t.s.core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).filter(|i| i.asset.ticker == "USDC") {
            i.deposit_enabled = false;
        }
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        ledger::save(&t.s.core, &x).await;
        tokio::time::timeout(Duration::from_secs(20), arb::core::sell::market(&t.s.core, x, arb::core::sell::BUTTON)).await.expect("продажа кончилась");
        assert_eq!((orders(&t), t.s.saved("X1").proceeds), ((2, 0), d("90.9")), "{:#?}", t.s.lines("X1"));
        let log = t.s.core.inner.deps.journal.list(1000, None).await.unwrap();
        assert!(log.iter().any(|r| r.message.contains("USDC домой сама не уедет и останется на кошельке DEX")), "{:#?}", log.iter().map(|r| &r.message).collect::<Vec<_>>());
    });
}

/// Продажа по рынку: кнопкой человека или по сроку.
async fn market(t: &Two, x: Deal, why: &str) {
    ledger::save(&t.s.core, &x).await;
    tokio::time::timeout(Duration::from_secs(20), arb::core::sell::market(&t.s.core, x, why)).await.expect("продажа кончилась");
}

/// Сделка, которую отдали человеку, — как она лежит в его записи, со счётчиком повторов с нуля: его сбрасывает нажатие.
fn handed(t: &Two, id: &str) -> (String, Deal) {
    let all = t.s.core.inner.alerts.lock().unwrap();
    let (key, (_, x)) = all.iter().find(|(_, (_, x))| x.id == id).expect("отдана человеку");
    let mut x = x.clone();
    x.unsent_retries = 0;
    (key.clone(), x)
}

async fn said(t: &Two, text: &str) -> bool {
    t.s.core.inner.deps.journal.list(1000, None).await.unwrap().iter().any(|r| r.message.contains(text))
}

/// Автоматика: маршрут не исполнился ни за R, ни за D — сделка у человека. Он жмёт «Продать», цена R та же, D теперь 50: начинают с R и за 50 не продают — отказы и порог
/// автоматики кнопке не указ.
#[test]
fn button_does_not_inherit_the_memory_of_the_bot() {
    alone(async {
        let t = desk("in-bot", "0.0100", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted; 20]);
        fail(&t, "USDT", &[ErrorCode::SwapReverted; 20]);
        tokio::time::timeout(Duration::from_secs(20), t.sell(&gain("N1"))).await.expect("повторы кончились");
        let (r, n) = orders(&t);
        assert!(r > 0 && n > 0, "{r} и {n}: {:#?}", t.s.lines("N1"));
        fail(&t, "USDT", &[]);
        price(&t, Some("0.005555"), None);
        market(&t, handed(&t, "N1").1, arb::core::sell::BUTTON).await;
        assert_eq!(orders(&t), (r + 3, n), "{:#?}", t.s.lines("N1"));
    });
}

/// Кнопка: ордер за R отклонён по цене, а на повторе за неё нет пути (или её убрали из списка монет). Предел известен — 89,991: за D 50 не продают, отказ называет её цену; за 90 — продают.
#[test]
fn button_keeps_its_limit_when_the_return_currency_is_gone() {
    alone(async {
        for (n, usdt, code, want) in
            [("O1", "0.005555", ErrorCode::NoRoute, (1, 0)), ("O2", "0.005555", ErrorCode::NotConfigured, (1, 0)), ("O3", "0.0100", ErrorCode::NoRoute, (1, 1))]
        {
            let t = desk(&format!("in-gone-{n}"), usdt, "0.0202").await;
            fail(&t, "USDC", &[ErrorCode::QuoteMismatch; 20]);
            *t.dex.then.lock().unwrap() = Some(code);
            market(&t, gain(n), arb::core::sell::BUTTON).await;
            assert_eq!(orders(&t), want, "{n}: {:#?}", t.s.lines(n));
            assert_eq!(said(&t, "за USDT сейчас 49.995 — ниже показанного").await, want.1 == 0, "{n}: {:#?}", t.s.lines(n));
        }
    });
}

/// Кнопка: за R пути нет с самого начала — цены, с которой сравнить D, нет. Продажи нет, в отказе — цена D. Автоматика в том же случае продаёт за D: порог у неё свой.
#[test]
fn button_without_a_price_of_the_plan_does_not_sell() {
    alone(async {
        let t = desk("in-dark", "0.0100", "0.0202").await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        market(&t, gain("P1"), arb::core::sell::BUTTON).await;
        assert_eq!((orders(&t), t.s.saved("P1").step), ((0, 0), Step::Halted), "{:#?}", t.s.lines("P1"));
        assert!(said(&t, "за USDT сейчас 90 — сравнить не с чем").await, "{:#?}", t.s.lines("P1"));
        market(&t, gain("P2"), "срок вышел").await;
        assert_eq!((orders(&t), t.s.saved("P2").proceeds), ((0, 1), d("90")), "{:#?}", t.s.lines("P2"));
    });
}

/// Второе нажатие не помнит первого. Тогда R стоила 60,6 и не исполнилась — предел около 60; теперь R 90,9, D 70: продают за R. Все три входа: алерт, остановленная сделка, запрос цены. Запрос цены
/// помнит, что ордер за R не исполнился, и предлагает обе: за D — кнопкой «здесь», не ниже показанного, за R — второй.
#[test]
fn new_press_forgets_the_old_limit() {
    alone(async {
        for entry in ["alert", "halted", "quoted", "quoted-d"] {
            let t = desk(&format!("in-press-{entry}"), "0.0055", "0.013467").await;
            t.s.set("notify.dialog_ttl_s", None, json!(600)).await;
            fail(&t, "USDC", &[ErrorCode::SwapReverted; 20]);
            let mut x = gain("M1");
            // Запрос цены считает выручку до площадки покупки: без пути домой кнопки у него нет.
            if entry.starts_with("quoted") {
                home(&t, &mut x, "0.5").await;
            }
            market(&t, x, arb::core::sell::BUTTON).await;
            assert_eq!(orders(&t), (3, 0), "{entry}: {:#?}", t.s.lines("M1"));
            fail(&t, "USDC", &[]);
            price(&t, Some("0.007778"), Some("0.0202"));
            let (alert_id, mut x) = handed(&t, "M1");
            let action = match entry {
                "alert" => ManualAction::SellNow { alert_id, net: None },
                "halted" => {
                    t.s.core.inner.alerts.lock().unwrap().remove(&alert_id);
                    x.step = Step::Halted;
                    ledger::save(&t.s.core, &x).await;
                    ManualAction::SellHalted { deal_id: x.id.clone(), net: None }
                }
                _ => {
                    let asked = t.s.core.sale_price_query(&format!("a.{alert_id}")).await.unwrap();
                    assert!(asked.text.contains("ордер за USDC не исполнился, по котировке вышло бы ") && asked.text.contains("или кнопкой «Продать за USDC на тек. месте» — за USDC, не меньше "), "{}", asked.text);
                    let (cur, plan) = asked.plan.unwrap_or_else(|| panic!("{}", asked.text));
                    assert_eq!(cur, "USDC");
                    if entry == "quoted" { plan } else { asked.here.unwrap() }
                }
            };
            let pressed = ManualCommand { action, source: CommandSource::Ui, by: None, at: Utc::now() };
            t.s.core.command(pressed).await.unwrap();
            until("продажа", &t, || t.s.saved("M1").proceeds > d("0")).await;
            let want = if entry == "quoted-d" { ((3, 1), d("70.002")) } else { ((4, 0), d("90.9")) };
            assert_eq!((orders(&t), t.s.saved("M1").proceeds), want, "{entry}: {:#?}", t.s.lines("M1"));
        }
    });
}

/// После кнопки дальше решает автоматика: предел кнопки (89,991) — не её порог. R отказана по этой цене, D 88,506 проходит 88 — продают за D, обычной продажей и по рынку.
#[test]
fn limit_of_the_button_is_not_the_threshold_of_the_bot() {
    alone(async {
        for by_market in [false, true] {
            let t = desk(&format!("in-after-{by_market}"), "0.005555", "0.0202").await;
            fail(&t, "USDC", &[ErrorCode::QuoteMismatch; 20]);
            market(&t, gain("T1"), arb::core::sell::BUTTON).await;
            assert_eq!(orders(&t), (3, 0), "{:#?}", t.s.lines("T1"));
            price(&t, Some("0.009834"), None);
            let x = handed(&t, "T1").1;
            if by_market {
                market(&t, x, "срок вышел").await;
            } else {
                tokio::time::timeout(Duration::from_secs(20), t.sell(&x)).await.expect("продажа кончилась");
            }
            assert_eq!((orders(&t), t.s.saved("T1").proceeds), ((3, 1), d("88.506")), "{:#?}", t.s.lines("T1"));
        }
    });
}

/// То же, но на повторе D откатилась: 91,08, с обменом дома 90,989 — выше предела 89,991. Снова за R — и слова те же.
#[test]
fn button_says_it_after_a_broken_route_too() {
    alone(async {
        let t = desk("in-button-back", "0.01012", "0.0202").await;
        let mut x = gain("X2");
        home(&t, &mut x, "0.5").await;
        for i in t.s.core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).filter(|i| i.asset.ticker == "USDC") {
            i.deposit_enabled = false;
        }
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        fail(&t, "USDT", &[ErrorCode::SwapReverted]);
        market(&t, x, arb::core::sell::BUTTON).await;
        assert_eq!((orders(&t), t.s.saved("X2").proceeds), ((2, 1), d("90.9")), "{:#?}", t.s.lines("X2"));
        assert!(said(&t, "USDC домой сама не уедет и останется на кошельке DEX").await, "{:#?}", t.s.lines("X2"));
    });
}

/// Кнопка: R не исполняется, за D по 90 ушло 8000 из 9000, и D упала до 50. Остаток за неё не продают: человек на 50 не соглашался. Снова пробуют R — до предела повторов.
#[test]
fn rest_of_the_button_keeps_a_limit() {
    alone(async {
        let t = desk("in-button-rest", "0.0100", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted; 20]);
        t.dex.main.0.replies.lock().unwrap().push_back(Reply::Upto("8000"));
        t.dex.main.0.after_order.lock().unwrap().push_back(level("0.005555", "500000"));
        market(&t, gain("R2"), arb::core::sell::BUTTON).await;
        let (r, n) = orders(&t);
        assert!(r > 1 && n == 1, "{r} и {n}: {:#?}", t.s.lines("R2"));
        assert_eq!((t.s.saved("R2").proceeds, t.s.saved("R2").qty), (d("80"), d("1000")));
    });
}

async fn press(t: &Two, action: ManualAction) -> Result<String, String> {
    t.s.core.command(ManualCommand { action, source: CommandSource::Ui, by: None, at: Utc::now() }).await
}

/// Остановленная сделка ждёт человека.
async fn waits(t: &Two, mut x: Deal) {
    x.step = Step::Halted;
    ledger::save(&t.s.core, &x).await;
}

/// Команда кнопки «Продать сейчас» (или «Продать и перегнать») в записи экрана — с пределом, если его назвал отказ.
fn button_of(t: &Two, id: &str, ret: bool) -> ManualAction {
    let all = t.s.core.manual_records();
    let r = all.iter().find(|r| r.deal_id == id).expect("записи нет");
    r.button(if ret { "sell_ret" } else { "sell_now" }).expect("кнопка").action.clone()
}

fn net(a: &ManualAction) -> Option<&SaleLeast> {
    match a {
        ManualAction::SellHalted { net, .. } | ManualAction::SellHaltedReturn { net, .. } | ManualAction::SellNow { net, .. } | ManualAction::SellNowReturn { net, .. } => net.as_deref(),
        _ => panic!("не продажа: {a:?}"),
    }
}

/// Вопрос перед «Да»: текст оценки и команда, которую пошлёт «Да».
async fn asks(t: &Two, id: &str, ret: bool) -> (String, ManualAction) {
    let (text, action, _) = question(t, button_of(t, id, ret)).await;
    (text, action)
}

/// То же о любой команде; третьей — вторая кнопка вопроса.
async fn question(t: &Two, mut action: ManualAction) -> (String, ManualAction, Option<(String, ManualAction)>) {
    let q = t.s.core.sale_question(&mut action).await.expect("у продажи есть оценка");
    (q.text.unwrap_or_else(|e| format!("Оценка недоступна: {e}")), action, q.other)
}

/// Вторые кнопки записи: код, надпись и команда.
fn others(t: &Two, id: &str) -> Vec<(String, String, ManualAction)> {
    let all = t.s.core.manual_records();
    let r = all.into_iter().find(|r| r.deal_id == id).expect("записи нет");
    r.buttons.into_iter().filter(|b| b.code.ends_with("_r")).map(|b| (b.code, b.title, b.action)).collect()
}

/// Нажали — и сделка продана.
async fn sells(t: &Two, id: &str, action: ManualAction) {
    press(t, action).await.unwrap();
    until("продажа", t, || t.s.saved(id).step == Step::Closed).await;
}

/// Нажали — и отказ: сделка снова ждёт, а сказали `text`.
async fn refuses(t: &Two, id: &str, action: ManualAction, text: &str) {
    press(t, action).await.unwrap();
    until_said(t, text).await;
    until("отказ", t, || matches!(t.s.saved(id).step, Step::Halted | Step::WaitingHuman)).await;
}

/// П7.3, часть 2. За R пути нет: оценка показывает D — 9000 × 0,0100 = 90, по худшей цене ордера (на 1 % ниже) 89,10 — и говорит почему. Число — в самой команде, «Да» продаёт по ней. Без
/// оценки продажи нет, но отказ сам показывает то же число, оно в команде кнопки, и следующее нажатие продаёт.
#[test]
fn no_route_for_r_shows_and_sells_d() {
    alone(async {
        for (ret, look) in [(false, true), (false, false), (true, true), (true, false)] {
            let t = desk(&format!("in-shown-{ret}-{look}"), "0.0100", "0.0202").await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            waits(&t, gain("S1")).await;
            let bare = button_of(&t, "S1", ret);
            assert_eq!(net(&bare), None);
            let offer = "продажа — за USDT, не меньше 89.10 USDT; путь домой не посчитан";
            let action = if look {
                let (text, action) = asks(&t, "S1", ret).await;
                assert!(ret || text.contains("+90.00 USDT") && text.contains("за USDC не продать: ") && text.contains(offer), "{text}");
                // Оценки нет — нет и числа.
                assert_eq!(net(&action).is_none(), text.starts_with("Оценка недоступна"), "{text}");
                action
            } else {
                bare
            };
            let action = if net(&action).is_some() {
                action
            } else {
                refuses(&t, "S1", action, offer).await;
                assert_eq!(orders(&t), (0, 0));
                // «Здесь» у оценки площадок — то, что даст сама кнопка: за D без показанной цены она не продаёт.
                assert!(!ret || t.s.lines("S1").iter().any(|x| x.contains("здесь (bsc_dex): нет котировки")), "{:#?}", t.s.lines("S1"));
                button_of(&t, "S1", ret)
            };
            assert_eq!(net(&action).map(|x| (x.gross, x.costs, x.way, x.stays)), Some((d("89.1"), d("0"), None, false)));
            sells(&t, "S1", action).await;
            assert_eq!((orders(&t), t.s.saved("S1").proceeds), ((0, 1), d("90")), "{ret} {look}: {:#?}", t.s.lines("S1"));
        }
    });
}

async fn until_said(t: &Two, text: &str) {
    for _ in 0..500 {
        if said(t, text).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не сказано: {text}");
}

/// Показали 89,10 за D. Она упала до 50 — не продают, и отказ показывает новое число: 49,50; на него человек и нажимает.
#[test]
fn shown_price_is_the_limit() {
    alone(async {
        let t = desk("in-limit-shown", "0.0100", "0.0202").await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        waits(&t, gain("L1")).await;
        let (_, action) = asks(&t, "L1", false).await;
        price(&t, Some("0.005555"), None);
        refuses(&t, "L1", action, "за USDT сейчас 49.995 — ниже показанного").await;
        until_said(&t, "не меньше 49.50 USDT").await;
        assert_eq!(orders(&t), (0, 0));
        sells(&t, "L1", button_of(&t, "L1", false)).await;
        assert_eq!((orders(&t), t.s.saved("L1").proceeds), ((0, 1), d("49.995")));
    });
}

/// Сама цена ордера — не ниже показанной. Показано 89,10; D теперь 89,208 — проходит, но на 1 % ниже это 88,32. Ордер ставят по 89,10 за всё: 0,0099 за монету.
#[test]
fn order_is_not_cheaper_than_shown() {
    alone(async {
        let t = desk("in-floor", "0.0100", "0.0202").await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        waits(&t, gain("W1")).await;
        let (_, action) = asks(&t, "W1", false).await;
        price(&t, Some("0.009912"), None);
        sells(&t, "W1", action).await;
        let worst: Vec<_> = t.dex.main.0.orders.lock().unwrap().iter().map(|(r, _)| r.worst_price.get()).collect();
        assert_eq!((worst, t.s.saved("W1").proceeds), (vec![d("0.0099")], d("89.208")));
    });
}

/// Котировка обещает 90, а на деле выходит меньше. Показано 89,10 — за это не продают. Отказ показывает число от границы, по которой отказали, на 1 % ниже, а не снова 89,10 от котировки: второе нажатие
/// продаёт. Проба даёт 63 — у исполнителя и у Universal Router: 62,37. Проба даёт 86,4, а налог сети оставляет 85,05: 84,20 (от пробы вышло бы 85,54, и кнопка отказывала бы вечно).
#[test]
fn real_exit_below_the_shown_price_is_refused_and_shown() {
    alone(async {
        for (i, (real, shown, got)) in [(Real::of("0.7", "1", false), "62.37", "63"), (Real::of("0.7", "1", true), "62.37", "63"), (Real::of("0.96", "0.945", false), "84.20", "85.05"), (Real::of("0.96", "0.945", true), "84.20", "85.05")].into_iter().enumerate() {
            let t = desk(&format!("in-real-{i}"), "0.0100", "0.0202").await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            t.dex.real.lock().unwrap().insert("USDT".into(), real);
            t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
            waits(&t, gain("T1")).await;
            let (text, action) = asks(&t, "T1", false).await;
            assert!(text.contains("не меньше 89.10 USDT"), "{text}");
            let shown = format!("не меньше {shown} USDT");
            refuses(&t, "T1", action, &shown).await;
            unmarked(&t, "T1").await;
            assert_eq!(t.s.saved("T1").proceeds, d("0"), "{:#?}", t.s.lines("T1"));
            // И новая оценка — от той же границы.
            let (text, action) = asks(&t, "T1", false).await;
            assert!(text.contains(&shown), "{text}");
            sells(&t, "T1", action).await;
            assert_eq!(t.s.saved("T1").proceeds, d(got), "{real:?}: {:#?}", t.s.lines("T1"));
        }
    });
}

/// Доля пробы — у каждой валюты своя. Человек выбрал USDC по 89,99, проба дала 79,99 из 90,9: следующая кнопка «Продать за USDC» обещает 79,19 и продаёт, а цена за USDT прежняя.
#[test]
fn real_exit_of_the_return_currency_is_remembered_too() {
    alone(async {
        let t = desk("in-real-r", "0.007778", "0.0202").await;
        t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted]);
        waits(&t, gain("T2")).await;
        refuses(&t, "T2", button_of(&t, "T2", false), "ордер за USDC не исполнился").await;
        until_said(&t, "за USDC, не меньше 89.99 USDT").await;
        t.dex.real.lock().unwrap().insert("USDC".into(), Real::of("0.88", "1", false));
        refuses(&t, "T2", others(&t, "T2")[0].2.clone(), "не меньше 69.30 USDT; путь домой не посчитан; или кнопкой «Продать за USDC» — за USDC, не меньше 79.19 USDT").await;
        assert_eq!((orders(&t), t.s.saved("T2").proceeds), ((2, 0), d("0")), "{:#?}", t.s.lines("T2"));
        sells(&t, "T2", others(&t, "T2")[0].2.clone()).await;
        assert_eq!((orders(&t), t.s.saved("T2").proceeds), ((3, 0), d("79.992")), "{:#?}", t.s.lines("T2"));
    });
}

/// Нажатие забывает долю прежней пробы: она уже в числе команды. Проба дала половину, показали 44,55; к новому нажатию выход снова полный, а ордер откатился по другой причине — показывают 89,10.
#[test]
fn press_forgets_the_old_probe() {
    alone(async {
        let t = desk("in-real-old", "0.0100", "0.0202").await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
        t.dex.real.lock().unwrap().insert("USDT".into(), Real::of("0.5", "1", false));
        waits(&t, gain("T3")).await;
        let (_, action) = asks(&t, "T3", false).await;
        refuses(&t, "T3", action, "не меньше 44.55 USDT").await;
        t.dex.real.lock().unwrap().clear();
        fail(&t, "USDT", &[ErrorCode::SwapReverted]);
        let was = messages(&t, "не меньше 89.10 USDT").await;
        press(&t, button_of(&t, "T3", false)).await.unwrap();
        for _ in 0..500 {
            if messages(&t, "не меньше 89.10 USDT").await > was { break }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (text, _) = asks(&t, "T3", false).await;
        assert!(text.contains("не меньше 89.10 USDT"), "{text}");
    });
}

/// Метку границы читает только ядро: ни в журнале, ни в хронологии, ни в записи с кнопками её нет; итог кнопки уходит в Telegram тем же текстом, что в журнал.
async fn unmarked(t: &Two, id: &str) {
    let log = t.s.core.inner.deps.journal.list(1000, None).await.unwrap();
    let log = log.into_iter().flat_map(|r| [Some(r.message), r.data.map(|x| x.to_string())]).flatten();
    let all = log.chain(t.s.lines(id)).chain(t.s.core.manual_records().into_iter().map(|r| serde_json::to_string(&r).unwrap()));
    let marked: Vec<_> = all.filter(|x| x.contains("граница 770")).collect();
    assert!(marked.is_empty(), "{marked:#?}");
}

/// То же у части: «Продать за USDC и перегнать», глубины за USDC — 8000 из 9000, и ордер части остановила граница.
#[test]
fn mark_of_a_part_is_not_shown() {
    alone(async {
        let t = desk("in-mark-part", "0.007778", "0.0202").await;
        t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted]);
        waits(&t, gain("M2")).await;
        refuses(&t, "M2", button_of(&t, "M2", false), "ордер за USDC не исполнился").await;
        until("вторая кнопка", &t, || others(&t, "M2").len() == 2).await;
        let action = others(&t, "M2")[1].2.clone();
        t.dex.real.lock().unwrap().insert("USDC".into(), Real::of("0.7", "1", false));
        *t.dex.second.0.bids.lock().unwrap() = level("0.0202", "8000");
        let was = messages(&t, "Не продано: ").await;
        press(&t, action).await.unwrap();
        for _ in 0..500 {
            if messages(&t, "Не продано: ").await > was { break }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (sent, lines) = (t.dex.second.0.orders.lock().unwrap().last().unwrap().0.qty, t.s.lines("M2"));
        assert_eq!((orders(&t), sent, t.s.saved("M2").proceeds), ((2, 0), d("8000"), d("0")), "{lines:#?}");
        assert!(lines.iter().any(|x| x.contains("повтор не сделан")), "{lines:#?}");
        unmarked(&t, "M2").await;
    });
}

/// Глубины у DEX — 8000 из 9000, за USDC и за USDT, а ордер за USDC откатывается каждый раз: «Продать и перегнать» продаёт часть.
async fn shallow(name: &str, retries: u32) -> Two {
    let t = desk(name, "0.0100", "0.0202").await;
    t.s.set("stuck.unsent_retries_max", None, json!(retries)).await;
    fail(&t, "USDC", &[ErrorCode::SwapReverted; 20]);
    for (shop, p) in [(&t.dex.main, "0.0100"), (&t.dex.second, "0.0202")] {
        *shop.0.bids.lock().unwrap() = level(p, "8000");
    }
    // Ордер за USDT глубину съедает; к остатку пул пополнили.
    t.dex.main.0.after_order.lock().unwrap().push_back(level("0.0100", "500000"));
    t
}

/// Количества ордеров за USDC и за USDT.
fn lots(t: &Two) -> (Vec<Decimal>, Vec<Decimal>) {
    let of = |s: &deod_661_common::shop::Shop| s.0.orders.lock().unwrap().iter().map(|(r, _)| r.qty).collect();
    (of(&t.dex.second), of(&t.dex.main))
}

/// Повтор есть: часть за USDC откатилась — её отказ помнят, и повтор продаёт ту же часть за USDT, а потом остаток: 80 + 10. Худшая цена — не ниже той, по которой продал бы ордер за USDC.
#[test]
fn refused_part_gives_way_to_net_money() {
    alone(async {
        let t = shallow("in-part-retry", 1).await;
        waits(&t, gain("Y1")).await;
        sells(&t, "Y1", button_of(&t, "Y1", true)).await;
        assert_eq!(lots(&t), (vec![d("8000")], vec![d("8000"), d("1000")]), "{:#?}", t.s.lines("Y1"));
        assert_eq!(t.s.saved("Y1").proceeds, d("90"));
    });
}

/// Повторов нет: отказ показывает обе цены за ту же часть и называет её — 8000 × 0,0099 = 79,20 за USDT, 8000 × 0,0202 × 0,5 × 0,99 = 79,992 за USDC. Число — только у «Продать и перегнать»: «Продать сейчас»
/// части не продаёт, и её вопрос чисел не стирает. USDT подешевела ниже показанного — ордера нет, показано новое число; вернулась — часть и остаток проданы за неё.
#[test]
fn refused_part_is_offered_by_itself() {
    alone(async {
        let t = shallow("in-part-shown", 0).await;
        waits(&t, gain("Y2")).await;
        refuses(&t, "Y2", button_of(&t, "Y2", true), "ордер за USDC не исполнился, по котировке вышло бы 80.80 USDT").await;
        let coin = asset().ticker;
        let both = |net: &str| format!("продажа — за USDT, 8000 из 9000 {coin}, не меньше {net} USDT; путь домой не посчитан; или кнопкой «Продать за USDC и перегнать» — за USDC, 8000 из 9000 {coin}, не меньше 79.99 USDT");
        until_said(&t, &both("79.20")).await;
        let codes = || others(&t, "Y2").into_iter().map(|x| x.0).collect::<Vec<_>>();
        let (text, now) = asks(&t, "Y2", false).await;
        assert!(net(&now).is_none() && !text.contains("не меньше"), "{text}");
        assert_eq!((net(&button_of(&t, "Y2", false)), codes()), (None, vec!["sell_ret_r".to_string()]));
        let (text, action) = asks(&t, "Y2", true).await;
        assert!(text.contains(&both("79.20")), "{text}");
        assert_eq!(net(&action).map(|x| (x.qty, x.gross, x.plan)), Some((d("8000"), d("79.2"), false)));
        *t.dex.main.0.bids.lock().unwrap() = level("0.0090", "8000");
        refuses(&t, "Y2", action, &both("71.28")).await;
        assert_eq!(lots(&t), (vec![d("8000")], vec![]), "{:#?}", t.s.lines("Y2"));
        *t.dex.main.0.bids.lock().unwrap() = level("0.0100", "8000");
        sells(&t, "Y2", button_of(&t, "Y2", true)).await;
        assert_eq!(lots(&t), (vec![d("8000")], vec![d("8000"), d("1000")]), "{:#?}", t.s.lines("Y2"));
        assert_eq!(t.s.saved("Y2").proceeds, d("90"));
    });
}

/// Предпросмотр удался, а не «Оценка недоступна»: выручка на площадке покупки уже дома, и возврат ничего не стоит. Каждый вопрос называет вторую кнопку так, как она подписана рядом с ним.
#[test]
fn question_names_the_button_next_to_it() {
    alone(async {
        let t = desk("in-names", "0.007778", "0.0202").await;
        t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted]);
        let mut x = gain("Q1");
        x.direction.buy_on = v("bsc_dex");
        waits(&t, x).await;
        refuses(&t, "Q1", button_of(&t, "Q1", false), "ордер за USDC не исполнился").await;
        until("вторые кнопки", &t, || others(&t, "Q1").len() == 2).await;
        for (ret, title, whither) in [(false, "Продать за USDC", "до возможного возврата выручки"), (true, "Продать за USDC и перегнать", "с возвратом на площадку покупки")] {
            let (text, action, other) = question(&t, button_of(&t, "Q1", ret)).await;
            assert!(text.starts_with("Если продать 9000 ") && text.contains(whither), "{text}");
            assert!(text.contains(&format!("или кнопкой «{title}» — за USDC, не меньше 89.99 USDT")), "{text}");
            assert_eq!((other.map(|x| x.0).as_deref(), net(&action).map(|x| x.qty)), (Some(title), Some(d(QTY))));
        }
    });
}

/// Ордер части отклонён, глубины на всё нет: предпросмотр «Продать и перегнать» сам считает ту же часть, по нынешней цене, — и за USDT, и за USDC (куплено за неё же: дома она ничего не стоит). «Продать
/// сейчас» части не продаёт: оценки у неё нет.
#[test]
fn question_of_a_part_counts_the_part() {
    alone(async {
        for plan in [false, true] {
            let t = shallow(&format!("in-part-asked-{plan}"), 0).await;
            let mut x = gain("Q2");
            x.direction.buy_on = v("bsc_dex");
            if plan {
                x.cash.as_mut().unwrap().buy = "USDC".into();
            }
            waits(&t, x).await;
            refuses(&t, "Q2", button_of(&t, "Q2", true), "ордер за USDC не исполнился").await;
            until("вторая кнопка", &t, || others(&t, "Q2").len() == 1).await;
            // После отказа обе подешевели: 8000 × 0,0090 = 72 и 8000 × 0,0200 × 0,5 = 80; на 1 % ниже — 71,28 и 79,20.
            for (shop, p) in [(&t.dex.main, "0.0090"), (&t.dex.second, "0.0200")] {
                *shop.0.bids.lock().unwrap() = level(p, "8000");
            }
            let coin = asset().ticker;
            let (cur, sum, least, gross) = if plan { ("USDC", "+80.00 USDT", "79.20", "79.2") } else { ("USDT", "+72.00 USDT", "71.28", "71.28") };
            let action = if plan { others(&t, "Q2")[0].2.clone() } else { button_of(&t, "Q2", true) };
            let (text, action, other) = question(&t, action).await;
            assert!(text.starts_with(&format!("Если продать 8000 из 9000 {coin} здесь")) && text.contains(sum) && text.contains("Остаток 1000 сюда не вошёл"), "{text}");
            assert!(text.contains(&format!("за {cur}, 8000 из 9000 {coin}, не меньше {least} USDT")), "{text}");
            assert_eq!(net(&action).map(|x| (x.qty, x.gross, x.plan)), Some((d("8000"), d(gross), plan)));
            assert_eq!(other.map(|x| x.0).as_deref(), (!plan).then_some("Продать за USDC и перегнать"));
            let (text, now, _) = question(&t, button_of(&t, "Q2", false)).await;
            assert!(text.starts_with("Оценка недоступна") && net(&now).is_none(), "{text}");
        }
    });
}

/// Показали 89,10 за USDT, пути за USDC не было. К нажатию она вернулась: 89,901, а USDT по котировке 90 — берут её, но ордер отказан: проба даёт 63 или просто откат. Второе нажатие той же кнопки продаёт за
/// USDC: котировке отказанной валюты больше не верят.
#[test]
fn refused_net_money_is_not_taken_by_its_quote() {
    alone(async {
        for probe in [true, false] {
            let t = desk(&format!("in-refused-net-{probe}"), "0.0100", "0.019978").await;
            t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            waits(&t, gain("J1")).await;
            let (_, action) = asks(&t, "J1", false).await;
            t.dex.no.lock().unwrap().clear();
            if probe {
                t.dex.real.lock().unwrap().insert("USDT".into(), Real::of("0.7", "1", false));
            } else {
                fail(&t, "USDT", &[ErrorCode::SwapReverted; 20]);
            }
            let shown = if probe { "62.37" } else { "89.10" };
            refuses(&t, "J1", action, &format!("за USDC по котировке вышло бы 89.90 USDT; продажа — за USDT, не меньше {shown} USDT")).await;
            assert_eq!((orders(&t), others(&t, "J1").len()), ((0, 1), 2), "{:#?}", t.s.lines("J1"));
            sells(&t, "J1", button_of(&t, "J1", false)).await;
            assert_eq!((orders(&t), t.s.saved("J1").proceeds), ((1, 1), d("89.901")), "{probe}: {:#?}", t.s.lines("J1"));
        }
    });
}

/// Обмен дома подешевел между показом и нажатием, количество то же: показано 89,10 − 0,63 = 88,47, это и есть предел. USDT теперь 88,92 с путём 0,09 — 88,83: продают, хотя с новым путём предел вышел бы 89,01.
#[test]
fn cheaper_way_home_does_not_raise_the_shown_price() {
    alone(async {
        let t = desk("in-cheaper-way", "0.0100", "0.0202").await;
        let mut x = gain("K1");
        home(&t, &mut x, "0.503").await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        waits(&t, x).await;
        let (_, action) = asks(&t, "K1", false).await;
        assert!(net(&action).is_some_and(|x| x.way.is_some_and(|w| w > d("0.5"))));
        *t.at.swap.lock().unwrap() = Some(d("0.5"));
        let asset = Asset { chain: None, ticker: "USDC".into(), contract: None };
        let level = |p| vec![PriceLevel { price: d(p), qty: d("1000000") }];
        let book = OrderBook { venue: v("bingx"), asset, bids: level("0.4"), asks: level("0.5"), exchange_time: None, received_at: Utc::now(), cash: Cash::Base };
        t.s.core.inner.market.write().unwrap().apply(MarketEvent::Book(book));
        price(&t, Some("0.00988"), None);
        sells(&t, "K1", action).await;
        assert_eq!((orders(&t), t.s.saved("K1").proceeds), ((0, 1), d("88.92")), "{:#?}", t.s.lines("K1"));
    });
}

/// Показали 49,50 за USDT. К нажатию проходят обе: USDC — 54,9, USDT — 90. Берут большую.
#[test]
fn better_of_two_passing_currencies_is_sold() {
    alone(async {
        for (id, usdt, usdc, sold, got) in [("B1", "0.0100", "0.0122", (0, 1), "90"), ("B2", "0.0060", "0.0122", (1, 0), "54.9")] {
            let t = desk(&format!("in-better-{id}"), "0.005555", usdc).await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            waits(&t, gain(id)).await;
            let (text, action) = asks(&t, id, false).await;
            assert!(text.contains("не меньше 49.50 USDT"), "{text}");
            t.dex.no.lock().unwrap().clear();
            price(&t, Some(usdt), None);
            sells(&t, id, action).await;
            assert_eq!((orders(&t), t.s.saved(id).proceeds), (sold, d(got)), "{id}: {:#?}", t.s.lines(id));
        }
    });
}

/// Отдельная сделка группы: путь домой (обмен по 0,503) из её выручки не вычтен нигде, кроме показанного числа, — граница ордера держит и его: 9000 × 0,0100 на 1 % ниже — 89,10, а не 88,47.
#[test]
fn bound_of_a_separate_deal_keeps_the_way_home() {
    alone(async {
        for left in [false, true] {
            let t = desk(&format!("in-apart-{left}"), "0.0100", "0.0202").await;
            let mut x = gain("A1");
            home(&t, &mut x, "0.503").await;
            if left {
                x.group = Some(Box::new(DealGroup { left: true, ..DealGroup::new("A1") }));
            }
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            waits(&t, x).await;
            let (text, action) = asks(&t, "A1", false).await;
            let x = net(&action).unwrap_or_else(|| panic!("{text}")).clone();
            assert!(x.way.is_some_and(|w| w > d("0.5")), "{x:?}");
            // На деле вышло бы 88,65: больше, чем останется после дороги, но показанного с дорогой не даёт.
            t.dex.real.lock().unwrap().insert("USDT".into(), Real::of("0.985", "1", false));
            t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
            refuses(&t, "A1", action, "повтор не сделан").await;
            assert_eq!((orders(&t).1, t.s.saved("A1").proceeds), (1, d("0")), "{:#?}", t.s.lines("A1"));
            let bound = t.dex.main.0.orders.lock().unwrap()[0].0.remeasure.clone().unwrap();
            assert_eq!((bound.floor.round_dp(6), bound.least().map(|x| x.round_dp(8))), (d("89.1"), Some(d("0.0099"))), "отдельная: {left}");
        }
    });
}

/// Дома нужна USDT: выручка в USDC поедет через обмен, и дорога стоит около 3. «Продать за USDC»: 90,9 по котировке, 89,991 по худшей цене, показано — за вычетом дороги. Проба даёт 88,6: больше показанного, но
/// не показанного с дорогой, — отказ. Следующее число — от неё, и продаёт.
#[test]
fn way_home_of_the_return_currency_is_in_its_bound() {
    alone(async {
        let t = desk("in-owed", "0.007778", "0.0202").await;
        t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted]);
        let mut x = gain("O1");
        home(&t, &mut x, "0.5").await;
        x.cash.as_mut().unwrap().buy = "USDT".into();
        *t.at.bid.lock().unwrap() = Some(d("0.4835"));
        {
            let asset = Asset { chain: None, ticker: "USDC".into(), contract: None };
            let level = |p| vec![PriceLevel { price: d(p), qty: d("1000000") }];
            let book = OrderBook { venue: v("bingx"), asset, bids: level("0.4835"), asks: level("0.5"), exchange_time: None, received_at: Utc::now(), cash: Cash::Base };
            t.s.core.inner.market.write().unwrap().apply(MarketEvent::Book(book));
        }
        waits(&t, x).await;
        refuses(&t, "O1", button_of(&t, "O1", false), "ордер за USDC не исполнился").await;
        until("вторая кнопка", &t, || others(&t, "O1").len() == 2).await;
        let action = others(&t, "O1")[0].2.clone();
        let x = net(&action).unwrap().clone();
        let way = x.way.expect("путь посчитан");
        assert!(x.gross == d("89.991") && way > d("2.9") && way < d("3.3"), "{x:?}");
        let share = Real::of("0.975", "1", false);
        assert!(d("90.9") * share.probe > x.gross - way && d("90.9") * share.probe < x.gross);
        t.dex.real.lock().unwrap().insert("USDC".into(), share);
        refuses(&t, "O1", action, "повтор не сделан").await;
        assert_eq!((orders(&t), t.s.saved("O1").proceeds), ((2, 0), d("0")), "{:#?}", t.s.lines("O1"));
        // Запись появляется раньше, чем в неё ложится новое число.
        let fresh = || t.s.core.manual_records().iter().flat_map(|r| &r.buttons).any(|b| b.code == "sell_now_r" && net(&b.action).is_some_and(|x| x.gross < d("89")));
        until("новое число", &t, fresh).await;
        sells(&t, "O1", others(&t, "O1")[0].2.clone()).await;
        assert_eq!((orders(&t), t.s.saved("O1").proceeds), ((3, 0), d("88.6275")), "{:#?}", t.s.lines("O1"));
    });
}

/// Показали 89,10 за продажу на DEX, а к «Да» сделка уже другая: монеты на бирже или за валюту возврата она больше не продаёт. Отказ сразу, ордеров ноль, запись на месте — у остановленной сделки и у алерта.
#[test]
fn number_of_another_deal_is_refused() {
    alone(async {
        for (i, (alert, moved)) in [(false, true), (false, false), (true, true), (true, false)].into_iter().enumerate() {
            let t = desk(&format!("in-other-{i}"), "0.0100", "0.0202").await;
            let change = |x: &mut Deal| {
                if moved {
                    x.at = v("bingx");
                } else {
                    x.cash.as_mut().unwrap().dex_out = None;
                }
            };
            let action = if alert {
                fail(&t, "USDC", &[ErrorCode::SwapReverted; 20]);
                fail(&t, "USDT", &[ErrorCode::SwapReverted; 20]);
                tokio::time::timeout(Duration::from_secs(20), t.sell(&gain("E1"))).await.expect("повторы кончились");
                let (key, _) = handed(&t, "E1");
                let (text, action) = asks(&t, "E1", false).await;
                assert!(net(&action).is_some(), "{text}");
                change(&mut t.s.core.inner.alerts.lock().unwrap().get_mut(&key).unwrap().1);
                action
            } else {
                t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
                waits(&t, gain("E1")).await;
                let (_, action) = asks(&t, "E1", false).await;
                change(t.s.core.inner.deals.lock().unwrap().get_mut("E1").unwrap());
                action
            };
            assert!(net(&action).is_some());
            let count = || (orders(&t), t.at.main.0.orders.lock().unwrap().len() + t.at.second.0.orders.lock().unwrap().len());
            let was = count();
            let e = press(&t, action).await.unwrap_err();
            assert!(e.contains("изменилась, пока вы решали") && e.contains("ничего не продано"), "{e}");
            a_while().await;
            assert_eq!(count(), was);
            assert!(t.s.core.manual_records().iter().any(|r| r.deal_id == "E1"), "запись на месте");
        }
    });
}

/// Часть ушла за валюту возврата — показанная цена остаётся остатку. «Продать за USDC» не меньше 89,99: ушло 8000, USDC упала вдвое — остаток 1000 не продают ни за неё (5,05 при доле 10), ни за USDT, хотя та
/// доле хватает (10,2): человек выбрал USDC. По цене за USDT (89,10) USDC вернулась и взяла 8000, потом упала вдвое — остаток, 10 при доле 9,90, ушёл за USDT.
#[test]
fn rest_after_the_return_currency_keeps_the_shown_price() {
    alone(async {
        let t = desk("in-rest-r", "0.0102", "0.0202").await;
        t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted]);
        waits(&t, gain("P1")).await;
        refuses(&t, "P1", button_of(&t, "P1", false), "ордер за USDC не исполнился").await;
        until("вторая кнопка", &t, || others(&t, "P1").len() == 2).await;
        let half = |t: &Two| {
            t.dex.second.0.replies.lock().unwrap().push_back(Reply::Upto("8000"));
            t.dex.second.0.after_order.lock().unwrap().push_back(level("0.0101", "500000"));
        };
        half(&t);
        refuses(&t, "P1", others(&t, "P1")[0].2.clone(), "за USDC сейчас 5.05 — ниже показанного").await;
        assert_eq!((orders(&t), t.s.saved("P1").qty), ((2, 0), d("1000")), "{:#?}", t.s.lines("P1"));

        let t = desk("in-rest-d", "0.0100", "0.0202").await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        waits(&t, gain("P2")).await;
        let (_, action) = asks(&t, "P2", false).await;
        t.dex.no.lock().unwrap().clear();
        half(&t);
        sells(&t, "P2", action).await;
        assert_eq!((orders(&t), t.s.saved("P2").qty), ((1, 1), d("0")), "{:#?}", t.s.lines("P2"));
    });
}

/// Путь домой у остатка — свой: обмен 1000 монет в девять раз дешевле. Показано 89,10 с путём 0,63; остатку 1000 за 9,40 — с путём 0,07 это 9,33 при доле 9,83: не продают. По 0,0100 — продают.
#[test]
fn way_home_of_the_rest_is_its_own() {
    alone(async {
        for (rest, sold) in [("0.0094", false), ("0.0100", true)] {
            let t = desk(&format!("in-way-{rest}"), "0.0100", "0.0202").await;
            let mut x = gain("Y1");
            home(&t, &mut x, "0.503").await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            waits(&t, x).await;
            let (_, action) = asks(&t, "Y1", false).await;
            t.dex.main.0.replies.lock().unwrap().push_back(Reply::Upto("8000"));
            t.dex.main.0.after_order.lock().unwrap().push_back(level(rest, "500000"));
            press(&t, action).await.unwrap();
            until("конец", &t, || matches!(t.s.saved("Y1").step, Step::Closed | Step::Halted) && orders(&t).1 > 0).await;
            assert_eq!((orders(&t).1, t.s.saved("Y1").qty), if sold { (2, d("0")) } else { (1, d("1000")) }, "{rest}: {:#?}", t.s.lines("Y1"));
        }
    });
}

/// Запрос цены: ордер за USDC не исполнился, а выручка за USDT домой не уедет — «здесь» за неё не посчитать. Кнопка «Продать за USDC» всё равно есть и продаёт.
#[test]
fn price_request_offers_the_return_currency_alone() {
    alone(async {
        let t = desk("in-ask-r", "0.0100", "0.0202").await;
        t.s.set("notify.dialog_ttl_s", None, json!(600)).await;
        t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted]);
        let mut x = gain("Q2");
        home(&t, &mut x, "0.5").await;
        waits(&t, x).await;
        refuses(&t, "Q2", button_of(&t, "Q2", false), "ордер за USDC не исполнился").await;
        for i in t.s.core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).filter(|i| i.asset.ticker == "USDT") {
            i.deposit_enabled = false;
        }
        let record = t.s.core.manual_records().into_iter().find(|r| r.deal_id == "Q2").unwrap().key;
        let asked = t.s.core.sale_price_query(&record).await.unwrap();
        assert!(asked.here.is_none() && asked.text.contains("; кнопкой «Продать за USDC на тек. месте» — за USDC, не меньше ") && !asked.text.contains("продажа — за USDT"), "{}", asked.text);
        let (cur, action) = asked.plan.unwrap_or_else(|| panic!("{}", asked.text));
        assert_eq!(cur, "USDC");
        press(&t, action).await.unwrap();
        until("продажа", &t, || t.s.saved("Q2").step == Step::Closed).await;
        assert_eq!((orders(&t), t.s.saved("Q2").proceeds), ((2, 0), d("90.9")), "{:#?}", t.s.lines("Q2"));
    });
}

/// Число — в команде, а не общее на сделку. Один вопрос назвал 89,10; D упала, другой вопрос назвал 49,50, его отменили. «Да» на первый за 49,995 не продаёт. То же — с кнопкой запроса цены.
#[test]
fn another_question_does_not_change_the_number() {
    alone(async {
        for asked in [false, true] {
            let t = desk(&format!("in-two-{asked}"), "0.0100", "0.0202").await;
            t.s.set("notify.dialog_ttl_s", None, json!(600)).await;
            let mut x = gain("U1");
            home(&t, &mut x, "0.5").await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            waits(&t, x).await;
            let action = if asked {
                let r = t.s.core.sale_price_query("d.U1").await.unwrap();
                assert!(r.text.contains(" USDT после пути домой"), "{}", r.text);
                r.here.unwrap()
            } else {
                asks(&t, "U1", false).await.1
            };
            price(&t, Some("0.005555"), None);
            let (text, _) = asks(&t, "U1", false).await;
            assert!(text.contains("не меньше 4") && text.contains(" USDT после пути домой"), "{text}");
            refuses(&t, "U1", action, "ниже показанного").await;
            assert_eq!(orders(&t), (0, 0), "{:#?}", t.s.lines("U1"));
        }
    });
}

/// R снова продаётся. Даёт 90,9 или 89,55 при D 89,10 — за неё, как в плане. Даёт 29,7 при показанных 89,10 — за D, пока та проходит; D упала до 49,995 — ни за одну, и отказ показывает D: она даёт больше.
#[test]
fn return_currency_is_back_only_at_the_shown_price() {
    alone(async {
        for (id, usdt, usdc, sold, proceeds) in [("V1", "0.0100", "0.0202", (1, 0), "90.9"), ("V4", "0.0099", "0.0199", (1, 0), "89.55"), ("V2", "0.0100", "0.0066", (0, 1), "90"), ("V3", "0.005555", "0.0066", (0, 1), "49.995")] {
            let t = desk(&format!("in-back-{id}"), "0.0100", usdc).await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            waits(&t, gain(id)).await;
            let (_, mut action) = asks(&t, id, false).await;
            t.dex.no.lock().unwrap().clear();
            price(&t, Some(usdt), None);
            if id == "V3" {
                refuses(&t, id, action, "за USDC сейчас 29.7 — ниже показанного; за USDT сейчас 49.995 — ниже показанного").await;
                until_said(&t, "не меньше 49.50 USDT").await;
                assert_eq!(orders(&t), (0, 0));
                action = button_of(&t, id, false);
            }
            sells(&t, id, action).await;
            assert_eq!((orders(&t), t.s.saved(id).proceeds), (sold, d(proceeds)), "{id}: {:#?}", t.s.lines(id));
            if sold == (1, 0) {
                // Предел уходит в запрос в валюте пары: 89,10 по K 0,5 — 178,2 USDC за всё и 0,0198 за монету. На 1 % ниже котировки V4 — 0,019701, это дешевле показанного.
                let r = t.dex.second.0.orders.lock().unwrap()[0].0.clone();
                let bound = r.remeasure.unwrap();
                let worst = if id == "V4" { "0.0198" } else { "0.019998" };
                assert_eq!((bound.floor, bound.least(), r.worst_price.get()), (d("178.2"), Some(d("0.0198")), d(worst)), "{id}");
            }
        }
    });
}

/// Маршрут R есть, а её ордер откатывается каждый раз; повторов 0, и цена R всё время другая. Первое нажатие показывает D, второе продаёт за неё: снова R пробовать незачем. Отказ R по цене держит
/// её так же, пока цена та же.
#[test]
fn broken_order_of_r_gives_way_to_d_on_the_second_press() {
    alone(async {
        for (code, moves, why) in [(ErrorCode::SwapReverted, true, "ордер за USDC не исполнился"), (ErrorCode::QuoteMismatch, false, "ордер за USDC по этой цене отклонён")] {
            let t = desk(&format!("in-reverts-{moves}"), "0.0100", "0.0202").await;
            t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
            fail(&t, "USDC", &[code; 20]);
            if moves {
                t.dex.second.0.after_order.lock().unwrap().extend(["0.0203", "0.0204", "0.0205"].map(|p| level(p, "500000")));
            }
            waits(&t, gain("R1")).await;
            let (text, action) = asks(&t, "R1", false).await;
            assert_eq!(net(&action), None, "{text}");
            refuses(&t, "R1", action, why).await;
            until_said(&t, "не меньше 89.10 USDT").await;
            assert_eq!(orders(&t), (1, 0), "{:#?}", t.s.lines("R1"));
            let (text, action) = asks(&t, "R1", false).await;
            assert!(text.contains(why), "{text}");
            sells(&t, "R1", action).await;
            assert_eq!((orders(&t), t.s.saved("R1").proceeds), ((1, 1), d("90")), "{:#?}", t.s.lines("R1"));
        }
    });
}

/// Ордер за R не исполнился, D дешевле: 70,002 против 90,9. Человек видит обе цены и две кнопки — в отказе, в записи и в вопросе. «Продать за USDC» продаёт только за неё: откатилась опять — снова обе, и бот сам
/// на D не перешёл; подешевела ниже показанного (не меньше 89,991) — отказ с новыми числами; исполнилась — 90,9. Просмотр и отмена памяти об отказе не трогают.
#[test]
fn person_chooses_between_two_currencies() {
    alone(async {
        for ret in [false, true] {
            let t = desk(&format!("in-choice-{ret}"), "0.007778", "0.0202").await;
            t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
            fail(&t, "USDC", &[ErrorCode::SwapReverted; 2]);
            let mut x = gain("C1");
            home(&t, &mut x, "0.5").await;
            // Возврат выключен: числа — без пути домой.
            x.cash.as_mut().unwrap().goes = Some(Goes::Off);
            waits(&t, x).await;
            assert!(others(&t, "C1").is_empty());
            let first = button_of(&t, "C1", ret);
            refuses(&t, "C1", first, "ордер за USDC не исполнился, по котировке вышло бы 90.90 USDT; продажа — за USDT").await;
            let both = "продажа — за USDT, не меньше 69.30 USDT; или кнопкой «Продать за USDC» — за USDC, не меньше 89.99 USDT";
            until_said(&t, both).await;
            let two = others(&t, "C1");
            assert_eq!(two.iter().map(|x| (x.0.as_str(), x.1.as_str())).collect::<Vec<_>>(), [("sell_now_r", "Продать за USDC"), ("sell_ret_r", "Продать за USDC и перегнать")]);
            // Вопрос называет кнопку так, как она подписана.
            let mine = if ret { both.replace("«Продать за USDC»", "«Продать за USDC и перегнать»") } else { both.to_string() };
            // Посмотрели и отменили — и D, и R, дважды: всё то же.
            for _ in 0..2 {
                let (text, action, other) = question(&t, button_of(&t, "C1", ret)).await;
                assert!(text.contains(&mine), "{text}");
                assert!(net(&action).is_some_and(|x| !x.plan));
                let (title, other) = other.expect("вторая кнопка вопроса");
                assert_eq!((title.as_str(), net(&other).is_some_and(|x| x.plan)), (two[usize::from(ret)].1.as_str(), true));
                let (text, action, other) = question(&t, two[usize::from(ret)].2.clone()).await;
                assert!(text.contains("продажа — за USDC, не меньше 89.99 USDT") && !text.contains("за USDT,"), "{text}");
                assert!(net(&action).is_some_and(|x| x.plan) && other.is_none());
            }
            // За USDC: откатилась опять.
            let (_, action, _) = question(&t, two[usize::from(ret)].2.clone()).await;
            let was = messages(&t, both).await;
            press(&t, action).await.unwrap();
            for _ in 0..500 {
                if messages(&t, both).await > was { break }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!((orders(&t), messages(&t, both).await > was), ((2, 0), true), "{:#?}", t.s.lines("C1"));
            // Подешевела до 81 ниже показанного.
            let action = others(&t, "C1")[usize::from(ret)].2.clone();
            price(&t, None, Some("0.0180"));
            refuses(&t, "C1", action, "за USDC сейчас 81 — ниже показанного").await;
            until_said(&t, "за USDT, не меньше 69.30 USDT").await;
            assert_eq!(orders(&t), (2, 0), "{:#?}", t.s.lines("C1"));
            // Вернулась.
            price(&t, None, Some("0.0202"));
            let sent = t.dex.second.0.orders.lock().unwrap().len();
            let (text, action, _) = question(&t, others(&t, "C1")[usize::from(ret)].2.clone()).await;
            sells(&t, "C1", action).await;
            assert_eq!((orders(&t), t.s.saved("C1").proceeds), ((3, 0), d("90.9")), "{text}: {:#?}", t.s.lines("C1"));
            let r = t.dex.second.0.orders.lock().unwrap()[sent].0.clone();
            assert!(r.remeasure.is_some_and(|x| x.least().is_some()), "предел — и у ордера за USDC");
        }
    });
}

/// Сколько раз бот это сказал.
async fn messages(t: &Two, text: &str) -> usize {
    let log = t.s.core.inner.deps.journal.list(1000, None).await.unwrap();
    log.iter().filter(|r| r.message.contains(text)).count()
}

/// Человек нажал «Продать за USDC», не меньше 89,99. К нажатию она подешевела до 81, а за USDT дали бы 99 — с запасом над показанным. Бот сам валюту не меняет: отказ, ордеров нет — ни за ту, ни за другую.
#[test]
fn choice_of_the_return_currency_is_not_replaced() {
    alone(async {
        let t = desk("in-choice-only", "0.0110", "0.0202").await;
        t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted]);
        waits(&t, gain("C3")).await;
        refuses(&t, "C3", button_of(&t, "C3", false), "ордер за USDC не исполнился").await;
        until("вторая кнопка", &t, || others(&t, "C3").len() == 2).await;
        let action = others(&t, "C3")[0].2.clone();
        assert!(net(&action).is_some_and(|x| x.plan && x.gross == d("89.991")), "{action:?}");
        price(&t, None, Some("0.0180"));
        refuses(&t, "C3", action, "за USDC сейчас 81 — ниже показанного").await;
        // Ордера за USDC в это нажатие не было — и отказ о нём не говорит: прежний забыт.
        until_said(&t, "за USDC сейчас 81 — ниже показанного. за USDC по котировке вышло бы 81.00 USDT; продажа — за USDT, не меньше 98.01 USDT").await;
        assert_eq!((orders(&t), t.s.saved("C3").proceeds), ((1, 0), d("0")), "{:#?}", t.s.lines("C3"));
    });
}

/// Ордер за R не исполнился, а домой она теперь не уедет: выбирать не из чего — кнопка одна, за D.
#[test]
fn second_button_needs_the_way_home() {
    alone(async {
        let t = desk("in-choice-shut", "0.0100", "0.0202").await;
        t.s.set("stuck.unsent_retries_max", None, json!(0)).await;
        fail(&t, "USDC", &[ErrorCode::SwapReverted]);
        let mut x = gain("C2");
        home(&t, &mut x, "0.5").await;
        waits(&t, x).await;
        refuses(&t, "C2", button_of(&t, "C2", false), "ордер за USDC не исполнился").await;
        until("вторая кнопка", &t, || others(&t, "C2").len() == 2).await;
        for i in t.s.core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).filter(|i| i.asset.ticker == "USDC") {
            i.deposit_enabled = false;
        }
        let (text, action, other) = question(&t, button_of(&t, "C2", false)).await;
        assert!(text.contains("USDC домой не уедет") && other.is_none() && net(&action).is_some(), "{text}");
        assert!(others(&t, "C2").is_empty());
    });
}

/// Вход USDT на биржу покупки закрыт: выручка за D домой не уедет. Это говорит и вопрос «Продать сейчас», и — раз оценки «с возвратом» тогда нет — отказ «Продать и перегнать» и следующий его
/// вопрос. Продаёт нажатие, которому это сказали. Вход закрылся уже после вопроса — не продают, а говорят.
#[test]
fn money_that_stays_on_the_dex_is_named() {
    alone(async {
        for (ret, late) in [(false, false), (true, false), (false, true)] {
            let t = desk(&format!("in-stays-{ret}-{late}"), "0.0100", "0.0202").await;
            let mut x = gain("M1");
            home(&t, &mut x, "0.5").await;
            x.cash.as_mut().unwrap().buy = "USDT".into();
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            waits(&t, x).await;
            let shut = || {
                for i in t.s.core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).filter(|i| i.asset.ticker == "USDT") {
                    i.deposit_enabled = false;
                }
            };
            if !late {
                shut();
            }
            let (text, mut action) = asks(&t, "M1", ret).await;
            let stays = "домой она сама не уедет, останется на DEX";
            assert_eq!((text.contains(stays), net(&action).is_some_and(|x| x.stays)), (!ret && !late, !ret && !late), "{text}");
            if ret || late {
                shut();
                refuses(&t, "M1", action, stays).await;
                assert_eq!(orders(&t), (0, 0), "{:#?}", t.s.lines("M1"));
                let (text, now) = asks(&t, "M1", ret).await;
                assert!(text.contains(stays), "{text}");
                action = now;
            }
            assert!(net(&action).is_some_and(|x| x.stays));
            sells(&t, "M1", action).await;
            assert_eq!((orders(&t), t.s.saved("M1").proceeds), ((0, 1), d("90")), "{ret} {late}: {:#?}", t.s.lines("M1"));
        }
    });
}

/// Предел остатка — та же доля. Показано 89,10 на 9000 монет, ушло 8000: остатку 1000 — 9,90. За 9,91 продают, за 9,85 — нет. Газ 3 остаток платит целиком: показано 89,1 − 3 = 86,10, остатку — 9,9 − 3,
/// и при той же цене он продаётся. То же с пределом от отказанного ордера за R: 89,991 на 9000 — 9,999 на 1000: остаток продают за D сразу, без лишнего ордера за R.
#[test]
fn limit_shrinks_with_the_rest() {
    alone(async {
        for (rest, gas, sold) in [("0.00991", None, true), ("0.00985", None, false), ("0.0100", Some("3"), true)] {
            let t = desk(&format!("in-share-{rest}"), "0.0100", "0.0202").await;
            t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
            *t.dex.gas.lock().unwrap() = gas.map(d);
            waits(&t, gain("H1")).await;
            let (text, action) = asks(&t, "H1", false).await;
            assert!(text.contains(if gas.is_some() { "не меньше 86.10 USDT" } else { "не меньше 89.10 USDT" }), "{text}");
            t.dex.main.0.replies.lock().unwrap().push_back(Reply::Upto("8000"));
            t.dex.main.0.after_order.lock().unwrap().push_back(level(rest, "500000"));
            press(&t, action).await.unwrap();
            until("конец", &t, || matches!(t.s.saved("H1").step, Step::Closed | Step::Halted) && orders(&t).1 > 0).await;
            let x = t.s.saved("H1");
            assert_eq!((orders(&t).1, x.qty), if sold { (2, d("0")) } else { (1, d("1000")) }, "{rest}: {:#?}", t.s.lines("H1"));
        }
        let t = desk("in-share-r", "0.0100", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch; 20]);
        t.dex.main.0.replies.lock().unwrap().push_back(Reply::Upto("8000"));
        market(&t, gain("H2"), arb::core::sell::BUTTON).await;
        assert_eq!((orders(&t), t.s.saved("H2").proceeds), ((1, 2), d("90")), "{:#?}", t.s.lines("H2"));
    });
}

/// Запрос цены: за R пути нет — «здесь» считают за D, с обменом дома, и кнопка продаёт за D.
#[test]
fn price_request_offers_net_money() {
    alone(async {
        let t = desk("in-ask", "0.0100", "0.0202").await;
        t.s.set("notify.dialog_ttl_s", None, json!(600)).await;
        let mut x = gain("Q1");
        home(&t, &mut x, "0.5").await;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        waits(&t, x).await;
        let asked = t.s.core.sale_price_query("d.Q1").await.unwrap();
        press(&t, asked.here.unwrap_or_else(|| panic!("{}", asked.text))).await.unwrap();
        until("продажа", &t, || t.s.saved("Q1").step == Step::Closed).await;
        assert_eq!((orders(&t), t.s.saved("Q1").proceeds), ((0, 1), d("90")), "{:#?}", t.s.lines("Q1"));
    });
}

/// Вложено 0: граница выхода — 0, но это порог автоматики, а не кнопка. R отклонена по цене, D 81 дешевле худшей цены того ордера (89,991) — продаётся сразу.
#[test]
fn zero_cost_deal_is_not_held_by_the_limit_of_the_button() {
    alone(async {
        let t = desk("in-zero", "0.0090", "0.0202").await;
        fail(&t, "USDC", &[ErrorCode::QuoteMismatch]);
        let mut x = gain("I1");
        (x.invested, x.spent) = (d("0"), d("0"));
        t.sell(&x).await;
        assert_eq!((orders(&t), t.s.saved("I1").proceeds), ((1, 1), d("81")), "{:#?}", t.s.lines("I1"));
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

/// За USDC уже не вышло, часть продана за USDT. Остатку глубину меряют за USDT же: 600 из 9000 — это часть. За USDC хватило бы на всё, но туда пути нет.
#[test]
fn part_is_measured_for_the_currency_that_sells() {
    alone(async {
        let t = desk("in-part", "0.0100", "0.0202").await;
        *t.dex.main.0.bids.lock().unwrap() = level("0.0100", "600");
        let mut x = gain("H6");
        x.sale_for.net = true;
        t.dex.no.lock().unwrap().insert("USDC".into(), ErrorCode::NoRoute);
        t.dex.fills.lock().unwrap().insert("USDC".into(), d(QTY));
        assert_eq!(arb::core::relay_part::here(&t.s.core, &x).await.map(|p| p.qty), Some(d("600")));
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
