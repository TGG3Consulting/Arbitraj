//! Файл: tests/multicur_directions_770.rs
//! Что проверяет: решение 770, П3.3 — монета с двумя парами на бирже: кадр пары считает только её направления; порядок пар — по прошлому спреду;
//! котировка DEX у пар одна на проход; паузы и «ждёт пополнения» — своей пары или валюты; делистинг и анонс — по парам.
//! Проверка механизма, не запись: пары к USDC и сделки СОСТАВЛЕНЫ (tests/multicur_two_common). У бота без списка всё прежнее —
//! tests/multicur_pass_single_770.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,multicur_guard,multicur_two}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_guard_common;
mod multicur_two_common;

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use arb::core::deal::Step;
use arb::core::evaluate_order::{self, pairs};
use arb::core::executor::{self, Start};
use arb::core::pass_quote::PassQuotes;
use arb::core::signal::State;
use arb::core::tick_plan::{Cfg, Next, Plan, Put, Run};
use arb::core::types::*;
use arb::core::{coin_ride, credit_event, delist_check, free_cash, ledger, limits, route_funds as rf, route_funds_hold as rfh, route_pause, tick};
use arb::gateway::delist_ann::{self, Ann, Known, Other};
use arb::gateway::events::MarketEvent;
use deod_661_common::{asset, d, deal, v};
use exec_range_common::alone;
use multicur_guard_common::{shim, way};
use multicur_two_common::{BASE, Two, until, usdc, ways};
use serde_json::json;

fn set(all: &[&str]) -> HashSet<VenueId> {
    all.iter().map(|x| v(x)).collect()
}

fn to_dex(cash: Cash) -> Direction {
    Direction { sell_on: v("bsc_dex"), ..ways(cash, BASE) }
}

/// Деньги есть у всех пар.
fn rich(_: &Direction) -> bool {
    false
}

/// Все направления монеты стенда.
fn dirs(t: &Two) -> Vec<Direction> {
    let coins = t.core().inner.coins.read().unwrap();
    arb::core::ticker_index::find(t.core(), &coins, &asset()).expect("монета стенда").directions()
}

/// План пересчётов: кадр пары — её валюта; кадры сливаются; тик всей площадки (пул, таймер) сильнее.
#[test]
fn pair_frame_is_merged_and_whole_tick_wins() {
    let now = Instant::now();
    let mut p = Plan::default();
    let Put::Spawn(first) = p.put_pair(&asset(), v("bingx"), usdc(), now) else { panic!("задачи не было") };
    let takes = |r: &Run| [way(), ways(usdc(), BASE), ways(BASE, usdc()), ways(usdc(), usdc())].map(|x| r.takes(&x));
    assert_eq!(takes(&first), [false, true, false, true]);
    let mut go = |puts: &[(&str, Option<Cash>)]| {
        for (venue, cash) in puts {
            let put = match cash {
                Some(c) => p.put_pair(&asset(), v(venue), c.clone(), now),
                None => p.put(&asset(), set(&[venue]), None, false, now),
            };
            assert!(matches!(put, Put::Queued));
        }
        match p.next(&asset(), None, Cfg::default(), now) {
            Next::Go(r) => takes(&r),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(go(&[("bingx", Some(BASE))]), [true, false, true, false]);
    assert_eq!(go(&[("bingx", Some(BASE)), ("poloniex", Some(usdc()))]), [true, false, true, true]);
    assert_eq!(go(&[("bingx", Some(BASE)), ("bingx", Some(usdc()))]), [true; 4]);
    assert_eq!(go(&[("bingx", Some(usdc())), ("bingx", None)]), [true; 4]);
    assert_eq!(go(&[("bingx", None), ("bingx", Some(usdc()))]), [true; 4]);
}

/// Кадр X/USDC биржи через поток тика: пересчитаны направления с этой парой и никакие другие; событие пула — все направления монеты на DEX.
#[test]
fn tick_recounts_only_its_pair() {
    alone(async {
        let t = Two::new("tick").await;
        t.with_dex();
        t.eval(&["bingx", "poloniex", "bsc_dex"]).await;
        let all = dirs(&t);
        let at = || -> HashMap<Direction, _> { all.iter().map(|x| (x.clone(), t.view(x).at)).collect() };
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tokio::spawn(tick::run(t.core().clone(), rx));
        for cash in [usdc(), BASE] {
            let was = at();
            let mut book = t.d1.r.s.bingx.full(&asset(), Side::Sell).book;
            (book.asks, book.cash, book.received_at) = (t.d1.till.asks.lock().unwrap().clone(), cash.clone(), chrono::Utc::now());
            tx.send(MarketEvent::Book(book)).await.unwrap();
            let mine = |x: &Direction| (x.buy_on == v("bingx") && x.buy_cash == cash) || (x.sell_on == v("bingx") && x.sell_cash == cash);
            until("пересчёт пары", || at().iter().all(|(x, a)| !mine(x) || *a > was[x])).await;
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let now = at();
            let moved: Vec<_> = all.iter().filter(|x| now[*x] > was[*x]).collect();
            assert!(!moved.is_empty() && moved.iter().all(|x| mine(x)), "{cash:?}: {moved:?}");
            assert!(moved.len() < all.len());
        }
    });
}

#[test]
fn order_by_last_spread() {
    let other = Direction { sell_on: v("mexc"), ..way() };
    let (a, b, c) = (way(), ways(usdc(), BASE), ways(usdc(), usdc()));
    let spread = |x: &Direction| [(&a, "1"), (&b, "3"), (&c, "2"), (&other, "9")].iter().find(|(y, _)| *y == x).map(|(_, s)| d(s));
    let got = pairs(vec![a.clone(), other.clone(), b.clone(), c.clone()], &[], spread, rich);
    // Место чужих площадок прежнее, хотя их спред больше.
    assert_eq!(got, [b.clone(), other.clone(), c.clone(), a.clone()]);
    // Равные спреды и повтор — порядок устойчив.
    assert_eq!(pairs(vec![c.clone(), a.clone(), b.clone()], &[], |_| Some(d("1")), rich), [c, a, b]);
}

#[test]
fn no_last_spread_main_currency_first() {
    let (a, b, c) = (way(), ways(usdc(), BASE), ways(usdc(), usdc()));
    for known in [vec![], vec![b.clone(), c.clone()]] {
        let got = pairs(vec![b.clone(), c.clone(), a.clone()], &[], |x| known.contains(x).then(|| d("5")), rich);
        assert_eq!(got, [a.clone(), b.clone(), c.clone()]);
    }
}

#[test]
fn deferred_directions_keep_order() {
    let (a, b, c) = (way(), ways(usdc(), BASE), ways(usdc(), usdc()));
    let spread = |x: &Direction| Some(if *x == c { d("3") } else if *x == b { d("2") } else { d("1") });
    // Отложенное b стоит на месте; a и c меняются между собой.
    assert_eq!(pairs(vec![b.clone(), a.clone(), c.clone()], std::slice::from_ref(&b), spread, rich), [b.clone(), c.clone(), a.clone()]);
    assert_eq!(pairs(vec![a.clone(), b.clone(), c.clone()], &[a.clone(), b.clone(), c.clone()], spread, rich), [a, b, c]);
}

/// То же на проходе ядра: первый проход — основная раньше; дальше — по спредам прошлого прохода; отложенное направление идёт на своём месте.
#[test]
fn pass_takes_pairs_by_last_spread() {
    alone(async {
        let t = Two::new("order").await;
        // У пар к USDC на poloniex K выше: спред второй пары больше.
        t.k("0.5", "0.9").await;
        let four = [way(), ways(usdc(), BASE), ways(BASE, usdc()), ways(usdc(), usdc())];
        let order = || {
            let mut all: Vec<_> = four.iter().map(|x| t.view(x)).collect();
            all.sort_by_key(|x| x.at);
            all
        };
        t.core().inner.spreads.write().unwrap().clear();
        t.eval(&["bingx"]).await;
        assert_eq!(order()[0].direction, way());
        t.eval(&["bingx"]).await;
        let got = order();
        assert!(got.windows(2).all(|x| x[0].spread_pct > x[1].spread_pct), "{:?}", got.iter().map(|x| x.spread_pct).collect::<Vec<_>>());
        assert_ne!(got[0].direction, way());
        let least = got[3].direction.clone();
        evaluate_order::store(arb::core::signal_deadline::owner(t.core()), &asset(), vec![(least.clone(), evaluate_order::Why::Cut)]);
        t.eval(&["bingx"]).await;
        let late = order();
        assert_eq!((&late[0].direction, &late[1].direction), (&least, &got[0].direction));
    });
}

/// Две пары на тех же площадках не ждут друг друга: монету берёт первая прошедшая, вторая — отказ «занято».
#[test]
fn first_to_pass_takes_coin() {
    alone(async {
        let t = Two::new("first").await;
        assert!(coin_ride::admit(t.core(), &ways(usdc(), usdc())).is_ok());
        assert!(coin_ride::admit(t.core(), &way()).is_err());
    });
}

/// Вторая пара берёт котировку DEX первой: сторону DEX спрашивают столько же раз, сколько без второй пары, а биржу — за каждую пару.
#[test]
fn two_pairs_one_dex_quote() {
    alone(async {
        let t = Two::new("dex").await;
        t.with_dex();
        let count = |t: &Two| {
            let all = std::mem::take(&mut *t.d1.till.asked.lock().unwrap());
            let dex = all.iter().filter(|x| x.0 == "bsc_dex").count();
            (dex, all.len() - dex)
        };
        count(&t);
        t.eval(&["bsc_dex"]).await;
        let two = count(&t);
        let (a, b) = (t.view(&to_dex(BASE)), t.view(&to_dex(usdc())));
        let (a, b) = (a.prices.expect("цены основной"), b.prices.expect("цены второй"));
        assert_eq!((a.sell, a.qty), (b.sell, b.qty), "котировка DEX и объём одни");
        assert_eq!(b.buy, a.buy / d("2"));
        t.only_main();
        t.eval(&["bsc_dex"]).await;
        let one = count(&t);
        assert!(one.0 > 0 && two.0 == one.0 && two.1 > one.1, "две пары {two:?}, одна {one:?}");
    });
}

/// Пулы сменились посреди прохода — прежняя котировка не годится; другой объём и другие площадки — тоже.
#[test]
fn pass_quote_dies_with_pools() {
    alone(async {
        let t = Two::new("pools").await;
        let core = t.core();
        let (one, two) = (to_dex(BASE), to_dex(usdc()));
        assert!(PassQuotes::wanted(std::slice::from_ref(&one)).is_none());
        let memo = PassQuotes::wanted(&[one.clone(), two.clone()]).expect("вторая пара есть");
        let q = d("10");
        let x = core.inner.deps.gw.get(&v("bsc_dex")).await.unwrap();
        let quote = arb::core::ask::Ask::of_coin(x.as_ref(), asset(), &BASE, None).price(Side::Sell, q).await.unwrap();
        memo.put(&one, Side::Sell, q, arb::core::pass_quote::generation(core, &one, Side::Sell), quote);
        assert!(memo.get(core, &two, Side::Sell, q).is_some());
        assert!(memo.get(core, &two, Side::Sell, d("11")).is_none() && memo.get(core, &two, Side::Buy, q).is_none());
        assert!(memo.get(core, &ways(usdc(), BASE), Side::Sell, q).is_none());
        core.inner.quote_cache.lock().unwrap().bump(&v("bsc_dex"), asset().contract.unwrap());
        assert!(memo.get(core, &two, Side::Sell, q).is_none());
    });
}

/// Таблица 5.2: чья пауза.
#[test]
fn pause_table() {
    alone(async {
        let t = Two::new("table").await;
        let mut x = deal("770-T", "1", "1");
        x.direction = ways(usdc(), usdc());
        let on = |at: &str, step, relays| {
            let mut y = x.clone();
            (y.at, y.step, y.relays) = (v(at), step, relays);
            route_pause::both(t.core(), &y)
        };
        assert!(!on("poloniex", Step::Closed, 0), "обычное закрытие — своя пара");
        assert!(!on("poloniex", Step::Halted, 0), "биржа не продала — своя пара");
        assert!(on("bingx", Step::Halted, 0), "монета не уехала");
        assert!(on("bingx", Step::Closed, 0), "продана не на площадке плана");
        assert!(on("poloniex", Step::Closed, 1), "был перегон");
        let mut y = x.clone();
        (y.direction, y.at) = (to_dex(usdc()), v("bsc_dex"));
        y.step = Step::Halted;
        assert!(route_pause::both(t.core(), &y), "продажа на DEX сорвалась");
        y.step = Step::Closed;
        assert!(!route_pause::both(t.core(), &y));
        y.buy = None;
        assert!(!route_pause::both(t.core(), &y), "отказ биржи в покупке — своя пара");
        y.direction.buy_on = v("bsc_dex");
        assert!(route_pause::both(t.core(), &y), "покупка на DEX не прошла");
    });
}

/// Стенд, где оба направления — кандидаты, а сделок нет: сухой режим.
async fn candidates(name: &str) -> Two {
    let t = Two::new(name).await;
    // Паузы «ждёт пополнения» — одни на процесс: прежний тест мог оставить свою.
    rf::clear();
    for (k, x) in [("dry.enabled", json!(true)), ("signal.min_hold_ms", json!(0)), ("signal.min_hold_updates", json!(1)), ("signal.anomaly_spread_pct", json!("1000")), ("signal.route_cooldown_s", json!(600))] {
        t.d1.r.s.set(k, None, x).await;
    }
    t.coins();
    t.eval(&["bingx", "poloniex"]).await;
    for x in [way(), ways(usdc(), usdc())] {
        assert_eq!(t.view(&x).state, State::Candidate, "{x:?}");
    }
    t
}

/// Какие направления на паузе после закрытия сделки `at` с шагом `step`.
async fn paused(name: &str, at: &str, step: Step) -> [bool; 2] {
    let t = candidates(name).await;
    let mut x = deal("770-P", "1", "1");
    (x.direction, x.at) = (ways(usdc(), usdc()), v(at));
    ledger::finish(t.core(), &mut x, step, "составлено").await;
    t.coins();
    t.eval(&["bingx", "poloniex"]).await;
    [way(), ways(usdc(), usdc())].map(|x| matches!(t.view(&x).state, State::Cooldown { .. }))
}

#[test]
fn route_failure_pauses_both() {
    alone(async { assert_eq!(paused("both", "bingx", Step::Halted).await, [true, true]) });
}

#[test]
fn pair_failure_pauses_one() {
    alone(async { assert_eq!(paused("one", "poloniex", Step::Halted).await, [false, true]) });
}

/// Обе пары ждут пополнения bingx.
async fn waiting(name: &str) -> (Two, Direction, Direction) {
    let t = Two::new(name).await;
    t.d1.r.s.set("venue.balance_events", Some("bingx"), json!(true)).await;
    rf::clear();
    let (a, b) = (way(), ways(usdc(), usdc()));
    for x in [&a, &b] {
        assert!(rf::hold(x, shim::epoch(x), chrono::Utc::now()));
    }
    (t, a, b)
}

/// Валюты кончились — направление останавливается раньше замка монеты; другая валюта той же биржи не ждёт.
#[test]
fn empty_currency_waits_before_coin_lock() {
    alone(async {
        let (t, a, b) = waiting("funds").await;
        let core = t.core();
        t.eval(&["bingx"]).await;
        let calc = t.calc(&a, "9000").await;
        match executor::accepted(core, calc).await {
            Start::NotTradable(why) => assert!(why.contains("ждёт пополнения bingx"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert!(coin_ride::admit(core, &a).is_ok(), "замок монеты не взят");
        rf::release_cash(&a.buy_on, &a.buy_cash);
        assert!(rfh::waits(core, &a).is_none() && rfh::waits(core, &b).is_some());
        // «Свободно 0», прочитанное предпроверкой, — та же пауза, в валюте пары; прежнее чтение или остаток не 0 — нет.
        rf::clear();
        let read = async |x: &Direction| (shim::epoch(x), free_cash::reads(core, x), limits::buy_free(core, x, None).await.unwrap().0);
        let (epoch, reads, free) = read(&b).await;
        assert_eq!(free, d("0"), "у стенда нет USDC");
        assert!(rfh::on_zero(core, &b, (epoch, reads + 1)).is_none(), "в этой предпроверке остаток не читали");
        assert!(rfh::on_zero(core, &b, (epoch, reads)).is_some());
        let (epoch, reads, free) = read(&a).await;
        assert!(free > d("0") && rfh::on_zero(core, &a, (epoch, reads)).is_none());
        assert!(rf::waiting(&b).is_some() && rf::waiting(&a).is_none());
    });
}

/// Судья 29.12: пополнение одной валюты не останавливает другую — ни основная вторую, ни вторая основную; на экране ждёт только своё направление.
#[test]
fn waiting_currency_never_stops_the_other() {
    alone(async {
        let t = candidates("apart").await;
        t.d1.r.s.set("venue.balance_events", Some("bingx"), json!(true)).await;
        let (a, b) = (way(), ways(usdc(), usdc()));
        for (short, free) in [(&a, &b), (&b, &a)] {
            rf::clear();
            assert!(rf::hold(short, shim::epoch(short), chrono::Utc::now()));
            assert!(rfh::waits(t.core(), short).is_some() && rfh::waits(t.core(), free).is_none());
            t.coins();
            t.eval(&["bingx", "poloniex"]).await;
            assert!(matches!(t.view(short).state, State::FundsWait { .. }), "{:?}", t.view(short).state);
            assert_eq!(t.view(free).state, State::Candidate);
        }
        rf::clear();
    });
}

#[test]
fn no_balance_events_no_hold() {
    alone(async {
        let t = Two::new("noevents").await;
        t.eval(&["bingx"]).await;
        rf::clear();
        let b = ways(usdc(), usdc());
        assert_eq!(limits::buy_free(t.core(), &b, None).await.unwrap().0, d("0"));
        assert!(rfh::on_zero(t.core(), &b, (shim::epoch(&b), 0)).is_none());
        assert!(rf::waiting(&b).is_none());
    });
}

fn change(ticker: &str, delta: &str) -> BalanceChange {
    BalanceChange {
        venue: v("bingx"),
        asset: Asset { chain: None, ticker: ticker.into(), contract: None },
        delta: d(delta),
        kind: BalanceKind::Other,
        own: true,
        tx_hash: None,
        at: chrono::Utc::now(),
        source: "составлено".into(),
        account: None,
        log_index: None,
    }
}

#[test]
fn other_currency_credit_does_not_wake() {
    alone(async {
        let (t, a, b) = waiting("credit").await;
        let old = shim::epoch(&b);
        credit_event::on_change(t.core(), change("BNB", "5")).await;
        credit_event::on_change(t.core(), change("USDC", "-5")).await;
        assert!(rf::waiting(&a).is_some() && rf::waiting(&b).is_some());
        credit_event::on_change(t.core(), change("USDC", "5")).await;
        assert!(rf::waiting(&a).is_some() && rf::waiting(&b).is_none(), "будит свою валюту");
        // Пополнение между ордером и отказом: пауза не ставится — только в этой валюте.
        assert!(!rf::hold(&b, old, chrono::Utc::now()));
        // Кнопка снимает все валюты биржи и сдвигает счётчики всех.
        let seen = [shim::epoch(&a), shim::epoch(&b)];
        assert_eq!(rf::release(&v("bingx")), 1);
        assert!(!rf::hold(&a, seen[0], chrono::Utc::now()) && !rf::hold(&b, seen[1], chrono::Utc::now()));
    });
}

/// Приход валюты списка — деньги: стоимость по K биржи (0,5).
#[test]
fn listed_currency_is_worth_its_k() {
    alone(async {
        let t = Two::new("usd").await;
        let usd = async |x: &str| credit_event::usd(t.core(), &v("bingx"), x, None, d("150")).await;
        assert_eq!((usd("USDT").await, usd("USDC").await), (Some(d("150")), Some(d("75"))));
        // Валюта в списке, а K для неё ещё нет — живая цена, как до списка.
        let live = usd("FDUSD").await;
        t.d1.r.s.set("venue.quote_list", Some("bingx"), json!(["USDT", "USDC", "FDUSD"])).await;
        assert!(live.is_some() && usd("FDUSD").await == live);
    });
}

#[test]
fn deal_close_releases_its_currency() {
    alone(async {
        let (t, a, b) = waiting("close").await;
        let mut x = deal("770-C", "1", "1");
        (x.direction, x.at) = (b.clone(), v("poloniex"));
        ledger::finish(t.core(), &mut x, Step::Closed, "составлено").await;
        assert!(rf::waiting(&a).is_some() && rf::waiting(&b).is_none());
    });
}

#[test]
fn delisted_pair_leaves_other() {
    alone(async {
        let t = Two::new("delist").await;
        t.eval(&["bingx"]).await;
        t.d1.r.s.set("delist.block_hours", None, json!("48")).await;
        let (core, now) = (t.core(), chrono::Utc::now());
        let ticker = arb::core::venue_ticker::ticker_on(core, &asset(), &v("bingx"));
        let soon = Some(now + chrono::Duration::hours(3));
        let put = |trading_end, withdraw_end| {
            let item = DelistItem { ticker: ticker.clone(), symbol: "X-USDC".into(), trading_end, withdraw_end, source: "составлено".into(), st: false, cash: usdc() };
            core.inner.delist.set(&v("bingx"), Delistings::of(vec![item]), now);
        };
        let back = Direction { buy_on: v("poloniex"), sell_on: v("bingx"), ..way() };
        let ok = async |x: &Direction| delist_check::check(core, x, now).await.is_ok();
        put(soon, None);
        assert!(ok(&way()).await && !ok(&ways(usdc(), BASE)).await, "снята своя пара");
        assert!(ok(&back).await && !ok(&Direction { sell_cash: usdc(), ..back.clone() }).await);
        // Закрывается вывод монеты: с биржи её не увезти, чем бы ни платили; продаже на бирже это не мешает.
        put(Some(now + chrono::Duration::hours(900)), soon);
        assert!(!ok(&way()).await && !ok(&ways(usdc(), BASE)).await);
        assert!(ok(&back).await);
    });
}

/// Монета есть только в паре к USDC — анонс делистинга её находит; анонс составлен по формату KuCoin.
#[test]
fn announced_coin_of_other_currency_is_closed() {
    let now = chrono::Utc::now();
    let title = "KuCoin Will Delist ABC and DEF";
    let desc = "The projects will be delisted at 08:00:00 on January 15, 2027 (UTC).";
    let anns = [Ann { list: Some("ABC and DEF".into()), title: title.into(), desc: desc.into(), url: None, at: now }];
    let map = |x: &[(&str, &str)]| x.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<HashMap<_, _>>();
    let since = now - chrono::Duration::hours(1);
    let main = map(&[("DEF", "DEF-USDT")]);
    let (got, _) = delist_ann::items(&anns, &HashMap::new(), &HashMap::new(), &Known { map: &main, quote: "USDT" }, since, "KuCoin");
    assert_eq!(got.iter().map(|i| (i.symbol.as_str(), i.cash.clone())).collect::<Vec<_>>(), [("DEF-USDT", BASE)]);
    let others = [Other { cash: usdc(), quote: "USDC".into(), map: map(&[("ABC", "ABC-USDC")]) }];
    let more = delist_ann::of_others(&anns, &HashMap::new(), &HashMap::new(), &others, since, "KuCoin");
    assert_eq!(more.iter().map(|i| (i.symbol.as_str(), i.cash.clone(), i.trading_end)).collect::<Vec<_>>(), [("ABC-USDC", usdc(), got[0].trading_end)]);
    let all = Delistings::of(got.into_iter().chain(more).collect());
    assert!(all.find("ABC", &usdc(), false).is_some() && all.find("ABC", &BASE, false).is_none());
}
