//! Файл: tests/multicur_k_path_770.rs
//! Что проверяет: решение 770, П4.1 — K на настоящем пути ядра: настройки биржи → задача K → проход монеты (цены, опорная цена, объём
//! проверки, ряд σ), контекст, подбор объёма кандидата, снимок решения, оценка продажи, курс газа. Курс у расчёта один от начала до конца.
//! Проверка механизма, не запись: стенд покупки tests/multicur_guard_common; пары ко второй валюте (USDC) стоят столько же единиц, сколько
//! к основной (USDT), поэтому при K = 0,5 каждая сумма в валюте сети ровно вдвое меньше.
//! Чистый расчёт на записанном стакане — tests/multicur_k_once_770.rs. Кто вызывает: cargo test.
//! От чего зависит: tests/{deod_661,exec_range,multicur_guard}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_guard_common;

use std::sync::Arc;
use std::time::Duration;

use arb::core::ask::{Ask, NO_RATE};
use arb::core::cash_rate_job;
use arb::core::costs::{self, Calc, Live, Source};
use arb::core::dirctx::DirCtx;
use arb::core::dry::Mode;
use arb::core::profit::{Verdict, decide};
use arb::core::registry::PairSide;
use arb::core::signal::Prices;
use arb::core::tick_plan::Run;
use arb::core::types::*;
use arb::core::sieve::{self, Sieve};
use arb::core::{Core, convert, evaluate, frozen, gas_low, relay_value, size_market, trade_ops};
use arb::gateway::events::MarketEvent;
use deod_661_common::{COIN, asset, d, pair, v};
use exec_range_common::alone;
use multicur_guard_common::{Desk, desk, shim, way};
use rust_decimal::Decimal;
use serde_json::json;

fn usdc() -> Cash {
    Cash::Named("USDC".into())
}

/// Направление стенда с валютами пар.
fn ways(buy: Cash, sell: Cash) -> Direction {
    Direction { buy_cash: buy, sell_cash: sell, ..way() }
}

const BASE: Cash = Cash::Base;

async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..500 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}");
}

struct Two {
    d1: Desk,
}

impl Two {
    fn core(&self) -> &Core {
        &self.d1.r.s.core
    }

    /// Обе биржи — со списком USDT, USDC и числом человека.
    async fn new(name: &str) -> Two {
        let t = Two { d1: desk(&format!("k-{name}")).await };
        for x in ["bingx", "poloniex"] {
            t.d1.r.s.set("venue.quote_list", Some(x), json!(["USDT", "USDC"])).await;
            t.d1.r.s.set("venue.quote_k_manual", Some(x), json!(true)).await;
        }
        cash_rate_job::start(t.core()).await;
        t.k("0.5", "0.5").await;
        t.market("1");
        t.coins();
        t.steady();
        assert!(t.d1.known(), "пересборка стёрла монету стенда");
        t
    }

    async fn k(&self, bingx: &str, poloniex: &str) {
        for (x, k) in [("bingx", bingx), ("poloniex", poloniex)] {
            self.d1.r.s.set("venue.quote_k", Some(x), json!([format!("USDC {k}")])).await;
        }
        let have = |x: &str, k: &str| self.core().inner.cash_rates.all().get(&v(x)).and_then(|m| m.get("USDC")).is_some_and(|r| r.k == d(k));
        until("K", || have("bingx", bingx) && have("poloniex", poloniex)).await;
    }

    /// Пары к обеим валютам: стаканы стенда, правила с минимумом суммы `min`.
    fn market(&self, min: &str) {
        let s = &self.d1.r.s;
        let mut m = self.core().inner.market.write().unwrap();
        for (shop, asks) in [(&s.bingx, self.d1.till.asks.lock().unwrap().clone()), (&s.polo, vec![])] {
            let mut rules = vec![];
            for cash in [BASE, usdc()] {
                let mut book = shop.full(&asset(), Side::Sell).book;
                (book.asks, book.cash) = (asks.clone(), cash.clone());
                m.apply(MarketEvent::Book(book));
                let mut p = pair(None);
                (p.cash, p.min_notional) = (cash, Some(d(min)));
                rules.push(p);
            }
            m.apply(shim::pairs(v(shop.0.id), vec![COIN.into()], rules));
        }
    }

    /// Ряд σ второй пары — тот же, что у стенда для основной (Desk::steady): до часа вперёд, проход монеты его не меняет.
    fn steady(&self) {
        let last = chrono::Utc::now() + chrono::Duration::hours(1);
        let mut vol = self.core().inner.vol.lock().unwrap();
        for i in 0..60 {
            let p = if i % 2 == 0 { d("0.0078") } else { d("0.0078234") };
            let at = last - chrono::Duration::seconds(590 - i * 10);
            vol.sample(&v("poloniex"), &asset(), &usdc(), Side::Sell, &v("bingx"), p, at, Some(60));
        }
    }

    /// Стаканы пар к основной валюте пусты: у монеты осталась одна пара — ко второй.
    fn only_second(&self) {
        for shop in [&self.d1.r.s.bingx, &self.d1.r.s.polo] {
            let mut b = shop.full(&asset(), Side::Sell).book;
            b.bids.clear();
            self.core().inner.market.write().unwrap().apply(MarketEvent::Book(b));
        }
    }

    /// Вторая пара монеты на обеих биржах открыта.
    fn coins(&self) {
        let mut coins = self.core().inner.coins.write().unwrap();
        let mut rows = coins.live.as_ref().clone();
        for p in rows.iter_mut().flat_map(|c| c.presence.iter_mut()).filter(|p| p.info.is_some()) {
            p.more = vec![PairSide { cash: usdc(), can_buy: true, can_sell: true, excluded: vec![] }];
        }
        coins.live = Arc::new(rows);
    }

    /// Проход монеты: цены направления.
    async fn pass(&self, dir: &Direction) -> Prices {
        let run = Run { venues: [v("bingx"), v("poloniex")].into(), first: Default::default(), pool: None };
        evaluate::evaluate(self.core(), &asset(), &run, chrono::Utc::now()).await;
        let all = self.core().inner.spreads.read().unwrap().clone();
        let view = all.get(dir).unwrap_or_else(|| panic!("нет строки {dir:?}")).clone();
        view.prices.unwrap_or_else(|| panic!("{:?}", view.state))
    }

    fn cx(&self, dir: &Direction) -> DirCtx {
        DirCtx::build(self.core(), dir).unwrap()
    }

    async fn calc(&self, dir: &Direction, qty: &str) -> Calc {
        costs::evaluate(self.core(), &self.cx(dir), d(qty)).await.unwrap()
    }
}

/// Деньги расчёта по порядку.
fn money(c: &Calc) -> [Decimal; 7] {
    [c.buy_avg, c.sell_avg, c.invested, c.proceeds, c.costs_usdt, c.profit_usd, c.spend_max]
}

/// `got` — это `want`, умноженное на `k`; последний знак Decimal зависит от порядка действий.
fn times(got: &Calc, want: &Calc, k: &str) {
    for (i, (g, w)) in money(got).into_iter().zip(money(want)).enumerate() {
        assert!((g - w * d(k)).abs() < d("0.000000000001"), "число {i}: {g} и {w} × {k}");
    }
}

/// № 1, 2, 4 на живом пути: вторая пара при K = 0,5 — ровно вдвое меньше основной; у каждой биржи свой K; комиссии в процентах те же.
#[test]
fn row_02_signal() {
    alone(async {
        let t = Two::new("signal").await;
        let base = t.pass(&way()).await;
        let both = t.pass(&ways(usdc(), usdc())).await;
        assert_eq!((both.buy, both.sell), (base.buy / d("2"), base.sell / d("2")));
        assert_eq!(both.fees_pct.round_dp(16), base.fees_pct.round_dp(16));
        assert_eq!(both.own, Some((base.buy, base.sell)));
        assert!(base.own.is_none(), "пара к валюте сети — без перевода");
        t.k("0.5", "0.25").await;
        let mixed = t.pass(&ways(usdc(), usdc())).await;
        assert_eq!((mixed.buy, mixed.sell), (base.buy / d("2"), base.sell / d("4")));
        let one = t.pass(&ways(BASE, usdc())).await;
        assert_eq!((one.buy, one.sell), (base.buy, base.sell / d("4")));
        // Расчёт на объём — то же.
        t.k("0.5", "0.5").await;
        let (a, b) = (t.calc(&way(), "9000").await, t.calc(&ways(usdc(), usdc()), "9000").await);
        times(&b, &a, "0.5");
        assert!(a.cash.is_none() && b.cash.is_some());
        assert_eq!((b.own_buy_worst().get(), b.own_spend_max()), (a.buy_worst.get(), a.spend_max), "в ордер — цена пары");
    });
}

/// № 3: опорная цена — в валюте сети; пары к основной валюте у монеты нет — по другой паре, через K.
#[test]
fn row_03_reference() {
    alone(async {
        let t = Two::new("reference").await;
        // Потолок 100 USDT, цена продавца 0,0080.
        assert_eq!(t.pass(&way()).await.qty, d("12500"));
        t.only_second();
        assert_eq!(t.pass(&ways(usdc(), usdc())).await.qty, d("25000"), "0,0080 USDC × 0,5 = 0,0040");
    });
}

/// № 8: минимум суммы пары для проверки сигнала — в валюте сети, один раз; на этом объёме правило биржи по сырой цене выполнено.
#[test]
fn row_08_probe_floor() {
    alone(async {
        let t = Two::new("probe").await;
        t.d1.r.s.set("signal.probe_usd", None, json!("0.01")).await;
        t.coins();
        for (k, min) in [("0.5", "4"), ("2", "4"), ("0.9998", "5"), ("1.0002", "5")] {
            t.k(k, k).await;
            t.market(min);
            t.only_second();
            let p = t.pass(&ways(usdc(), usdc())).await;
            let want = d(min) / d("0.0080");
            assert_eq!(p.qty.round_dp(12), want, "K {k}");
            // Ордер ровно на минимум: перебор и окончательная проверка согласны.
            let c = t.calc(&ways(usdc(), usdc()), &want.to_string()).await;
            assert_eq!(want * c.own_buy_worst().get(), d(min), "K {k}");
            let less = want - d("0.01");
            assert!(costs::evaluate(t.core(), &t.cx(&ways(usdc(), usdc())), less).await.is_err(), "K {k}: меньше минимума");
        }
    });
}

/// № 8: участки перебора — по сырому стакану и сырым правилам: граница та же, что у окончательной проверки, при любом K.
#[test]
fn row_08_regions() {
    alone(async {
        let t = Two::new("regions").await;
        t.market("85.5");
        for k in ["0.5", "2", "0.9998", "1.0002"] {
            t.k(k, k).await;
            let cx = t.cx(&ways(usdc(), usdc()));
            let p = arb::core::size_curve::params(t.core(), &cx, d("1000"), d("0.0080"), None).unwrap();
            // 9000 монет по 0,0095 и дальше по 0,0094: 85,5 USDC набирается ровно на первом уровне.
            assert_eq!(p.ext.sell_regions.first().map(|r| r.0), Some(d("9000")), "K {k}");
            assert_eq!(p.buy_breaks.first(), Some(&d("6000")));
        }
    });
}

/// О3: смена K — не движение цены: ряд σ второй пары тот же, что при неизменном K.
#[test]
fn k_change_keeps_sigma() {
    alone(async {
        let t = Two::new("sigma").await;
        let dir = ways(usdc(), usdc());
        *t.core().inner.vol.lock().unwrap() = Default::default();
        t.pass(&dir).await;
        t.k("0.4", "0.8").await;
        let p = t.pass(&dir).await;
        assert_eq!(p.buy, d("0.4") * p.own.unwrap().0);
        let now = chrono::Utc::now() + chrono::Duration::seconds(1);
        let mut row = t.core().inner.vol.lock().unwrap();
        for (at, side, to) in [("bingx", Side::Buy, "poloniex"), ("poloniex", Side::Sell, "bingx")] {
            let s = row.sigma(&v(at), &asset(), &usdc(), side, &v(to), 60, now);
            assert!(s.as_ref().map_or(true, |x| x.is_zero()), "{at}: {s:?}");
        }
    });
}

/// Подбор объёма кандидата на настоящем пути: бюджет — в валюте сети, при K = 0,5 на него берут вдвое больше монет.
#[test]
fn size_point_sees_unit() {
    alone(async {
        let t = Two::new("size").await;
        let picked = async |dir: Direction| match decide(t.core(), &dir, &Mode::Live).await {
            Verdict::Accept(c) => c,
            Verdict::Reject { reason, .. } => panic!("{reason}"),
        };
        let (a, b) = (picked(way()).await, picked(ways(usdc(), usdc())).await);
        assert!(a.spend_max <= d("100") && b.spend_max <= d("100"));
        assert!(b.spend_max > d("95"), "{}", b.spend_max);
        let more = b.qty / a.qty;
        assert!(more > d("1.9") && more < d("2.1"), "{} и {}", a.qty, b.qty);
        assert!(b.own_spend_max() > d("190"), "в ордер — деньги пары");
    });
}

/// М2: курс у расчёта один. K сменился посреди него — контекст, снимок решения и расчёт по нему считают по прежнему; новый расчёт — по новому.
#[test]
fn one_calc_one_k_and_decision_keeps_plan_k() {
    alone(async {
        let t = Two::new("one").await;
        let dir = ways(usdc(), usdc());
        let cx = t.cx(&dir);
        let plan = costs::evaluate(t.core(), &cx, d("9000")).await.unwrap();
        t.k("0.9", "0.1").await;
        assert_eq!(money(&costs::evaluate(t.core(), &cx, d("9000")).await.unwrap()), money(&plan));
        let fz = frozen::take(t.core(), &plan).await.unwrap();
        let at = fz.decided.as_ref().unwrap();
        assert_eq!(at.cx.unit.as_ref(), plan.cash.as_ref().map(|c| &c.unit));
        assert_eq!(money(&costs::evaluate_on(t.core(), &at.cx, d("9000"), Some(&fz)).await.unwrap()), money(&plan));
        let rows = |b: UnitBook<'_>, side| b.rows(side)[0].price;
        assert_eq!((rows(fz.book(false).unwrap(), Side::Buy), rows(fz.book(true).unwrap(), Side::Sell)), (d("0.0040"), d("0.00475")));
        let fresh = t.calc(&dir, "9000").await;
        let same = |a: Decimal, b: Decimal| assert_eq!(a.round_dp(16), b.round_dp(16));
        same(fresh.buy_avg * d("5"), plan.buy_avg * d("9"));
        same(fresh.sell_avg * d("5"), plan.sell_avg);
    });
}

/// № 9, 14, 21: оценка продажи и перегона, цена третьей монеты — в валюте сети сделки: цена биржи-источника × её K, один раз.
#[test]
fn row_09_sale_and_third_coin() {
    alone(async {
        let t = Two::new("sale").await;
        let (core, q) = (t.core(), d("1000"));
        // Сеть сделки — на USDC: пара к USDT стоит вдвое больше USDC.
        let unit = arb::core::cash_rate::unit(core, "USDC", true).unwrap();
        let sale = async |cash: Cash, unit| {
            let got = trade_ops::sell_quote_unit(core, None, &v("poloniex"), &asset(), &cash, q, None, None, unit).await;
            got.map(|(_, x)| x).map_err(|e| e.message).unwrap()
        };
        let (was, is) = (sale(BASE, None).await, sale(BASE, Some(&unit)).await);
        assert_eq!((is.0, is.1.avg_price), (was.0 * d("2"), was.1.avg_price * d("2")));
        assert_eq!(is.1.own_price().get(), was.1.avg_price);
        let book = is.2.unwrap().snap;
        assert_eq!(book.own().unwrap().best(Side::Sell).unwrap().get(), d("0.0095"));
        assert_eq!(book.unit().unwrap().best(Side::Sell).unwrap().get(), d("0.0190"));
        // Пара к USDC у той же сделки — уже в валюте сети: ни умножения, ни пометки.
        let own = sale(usdc(), Some(&unit)).await;
        assert!(own.0 == was.0 && own.1.raw.is_none());
        let there = async |unit| relay_value::value_in(core, &v("bingx"), &v("poloniex"), &asset(), d("9000"), None, None, None, unit).await.unwrap().0;
        let (a, b) = (there(None).await, there(Some(&unit)).await);
        assert_eq!((b.net, b.proceeds, b.avg), (a.net * d("2"), a.proceeds * d("2"), a.avg * d("2")));
        let price = async |unit| convert::quote_one(&core.inner.deps, &v("bingx"), &asset(), q, unit).await.unwrap();
        assert_eq!(price(Some(&unit)).await, price(None).await * d("2"));
        // Те же курсы берут затраты расчёта и низ цены газа.
        let mut cx = t.cx(&way());
        let gas = [Cost::new(CostKind::Gas, q, "GASX", false)];
        let live = Live { core, src: None };
        let one = |r: convert::Rates| r.prices["GASX"];
        let was = one(live.rates(&cx, COIN, d("0.008"), &gas).await.unwrap());
        for x in ["bingx", "poloniex"] {
            let mut b = t.d1.r.s.polo.full(&asset(), Side::Sell).book;
            (b.venue, b.asset.ticker, b.asks) = (v(x), "BNB".into(), vec![PriceLevel { price: d("600"), qty: d("10") }]);
            core.inner.market.write().unwrap().apply(MarketEvent::Book(b));
        }
        assert_eq!(gas_low::price(core, &cx, &v("bsc_dex")), d("600"));
        cx.unit = Some(unit);
        cx.quote = vec!["USDC".into(), "USDC".into()];
        assert_eq!(one(live.rates(&cx, COIN, d("0.008"), &gas).await.unwrap()), was * d("2"));
        assert_eq!(gas_low::price(core, &cx, &v("bsc_dex")), d("1200"));
    });
}

/// О1 критика П4.1: вопрос двери о паре ко второй валюте без курсов — отказ, площадку не спрашивают; продажа — тоже. Курсы даны — ответ есть.
#[test]
fn ask_without_rates_is_refused() {
    alone(async {
        let t = Two::new("door").await;
        let (core, q) = (t.core(), d("1000"));
        let x = core.inner.deps.gw.get(&v("poloniex")).await.unwrap();
        let unit = arb::core::cash_rate::unit(core, "USDT", true).unwrap();
        let ask = |cash: Cash, unit| Ask::of_coin(x.as_ref(), asset(), &cash, unit);
        for e in [ask(usdc(), None).price(Side::Sell, q).await, ask(usdc(), None).price_sized(Side::Sell, q).await] {
            let e = e.unwrap_err();
            assert!(e.code == NO_RATE && e.message.contains("сумма в чужой валюте (USDC)"), "{e}");
        }
        let own = ask(usdc(), None).price_own(Side::Sell, q).await.unwrap();
        let given = ask(usdc(), Some(&unit)).price(Side::Sell, q).await.unwrap();
        assert_eq!((given.avg_price * d("2"), own.cash), (own.avg_price, usdc()));
        assert!(ask(BASE, None).price(Side::Sell, q).await.is_ok());
        let e = trade_ops::sell_quote_unit(core, None, &v("poloniex"), &asset(), &usdc(), q, None, None, None).await.err().unwrap();
        assert!(e.message.contains("сумма в чужой валюте (USDC)"), "{e}");
    });
}

/// О3 критика П4.1: нет K у идущей сделки — один исход на бирже и на DEX: код «не повторять» (застрявшая монета и перегон по нему сразу
/// останавливают сделку, core/stuck_quote.rs) и причина.
#[test]
fn sale_without_rate_stops_the_same_way() {
    alone(async {
        let t = Two::new("no-k").await;
        let core = t.core();
        let mut unit = arb::core::cash_rate::unit(core, "USDC", true).unwrap();
        unit.rates = arb::core::cash_unit::Rates::new("USDC", Default::default());
        let mut seen = vec![];
        for x in ["poloniex", "bsc_dex"] {
            // Без курсов тот же вопрос отвечает: отказ ниже — только из-за K.
            for (unit, ok) in [(None, true), (Some(&unit), false)] {
                let got = trade_ops::sell_quote_unit(core, None, &v(x), &asset(), &BASE, d("1000"), None, None, unit).await;
                assert_eq!(got.is_ok(), ok, "{x}: {:?}", got.as_ref().err());
                seen.extend(got.err().map(|e| (x, e)));
            }
        }
        for (x, e) in &seen {
            assert!(!e.retry_safe() && !e.sent && arb::core::stuck_quote::not_configured(e), "{x}: {e:?}");
        }
        assert_eq!(seen.len(), 2);
        assert!(seen[0].1.message.contains("нет K для USDC"), "{}", seen[0].1);
        // У DEX списка валют нет: причина — её основная валюта.
        assert!(seen[1].1.message.contains("а не валюта сети USDC"), "{}", seen[1].1);
    });
}

/// № 7, 35 на настоящем пути: отсев кандидата и снимок верха объёма видят стаканы в валюте сети — граница прибыли при K = 0,5 вдвое ниже.
#[test]
fn sieve_and_top_see_unit() {
    alone(async {
        let t = Two::new("sieve").await;
        // Порог, которого не взять: отсев называет свою границу.
        t.d1.r.s.set("money.min_profit_usd", None, json!("100000")).await;
        t.coins();
        let top = async |dir: Direction| match sieve::check(t.core(), &dir).await.sieve {
            Sieve::Cut { data, .. } => serde_json::from_value::<Decimal>(data["best"]["max_u"].clone()).unwrap(),
            other => panic!("{other:?}"),
        };
        let (a, b) = (top(way()).await, top(ways(usdc(), usdc())).await);
        assert!(a > Decimal::ZERO && (b * d("2") - a).abs() < d("0.000001"), "{a} и {b}");
        let built = size_market::build(t.core(), &t.cx(&ways(usdc(), usdc()))).await.unwrap_or_else(|e| panic!("{e:?}"));
        let first = |sell, side| built.frozen.book(sell).unwrap().rows(side)[0].price;
        assert_eq!((first(false, Side::Buy), first(true, Side::Sell)), (d("0.0040"), d("0.00475")));
    });
}
