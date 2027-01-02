//! Файл: tests/multicur_k_once_770.rs
//! Что проверяет: решение 770, П4.1 (К23, таблица 4.4 проекта) — K входит в каждую сумму расчёта ровно один раз, только в двери ask.rs, у
//! каждой биржи свой и умножением; в ордер, правила пары и коридор идёт цена пары.
//! Стакан — запись CAKE (BingX), правила пары и сеть — запись. K, подпись второй валюты и вторая биржа СОСТАВЛЕНЫ: пар CAKE к USDC в записях
//! нет. Покупка — на bingx за USDC (K 0,5), продажа — на gate за FDUSD (K 0,25), валюта сети USDT.
//! Полный путь ядра — tests/multicur_k_path_770.rs. Кто вызывает: cargo test. От чего зависит: tests/{size,sieve}_common, arb::core.

mod multicur_cases_common;
mod sieve_common;
mod size_common;
mod t533_common;

use std::collections::HashMap;
use std::sync::Arc;

use arb::core::Core;
use arb::core::ask::{self, View};
use arb::core::bound_in::{SideIn, assemble};
use arb::core::cash_rate::{Rate, Table};
use arb::core::cash_unit::Rates;
use arb::core::costs::{self, Calc};
use arb::core::dirctx::DirCtx;
use arb::core::frozen::Frozen;
use arb::core::size::Fail;
use arb::core::types::*;
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::{BookFee, FrozenBook};
use arb::gateway::price_band::PriceBand;
use rust_decimal::Decimal;
use sieve_common::Way;
use size_common::{Rec, d};

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

fn named(t: &str) -> Cash {
    Cash::Named(t.into())
}

/// Курсы: у bingx и gate K одних и тех же валют разные — чужой K виден сразу.
fn unit(net: &str, bingx: &str, gate: &str) -> Unit {
    let rate = |k: &str| Rate { k: d(k), manual: true, at: chrono::Utc::now(), from: "тест".into(), was: None };
    let both = |k: &str| HashMap::from([("USDC".to_string(), rate(k)), ("FDUSD".to_string(), rate(k))]);
    let table: Table = HashMap::from([(v("bingx"), both(bingx)), (v("gate"), both(gate))]);
    Unit { rates: Rates::new(net, Arc::new(table)), base: mains(&[("bingx", "USDT"), ("gate", "USDT"), ("bsc_dex", "USDT")]) }
}

/// Основные валюты бирж, у каждой — список валют.
fn mains(all: &[(&str, &str)]) -> Arc<Mains> {
    Arc::new(all.iter().map(|(x, name)| (v(x), Main { name: name.to_string(), listed: true })).collect())
}

/// Отказ двери: код NO_RATE (без повтора) и текст.
fn no_rate(r: arb::gateway::errors::GatewayResult<Quote>) -> String {
    let e = r.expect_err("отказ");
    assert_eq!(e.code, ask::NO_RATE);
    assert!(!arb::core::op_error::OpError::from(&e).retry_safe());
    e.message
}

/// Снимок стороны: запись, помеченная парой к `cash`; комиссия — в ней же.
fn snap(rec: &Rec, venue: &str, side: Side, cash: Cash) -> FrozenBook {
    let cur = match &cash {
        Cash::Named(t) => t.to_string(),
        _ => "USDT".into(),
    };
    let fee = BookFee { rate: d("0.001"), per_coin: false, asset: cur, paid_in: None };
    let mut b = sieve_common::frozen_with(rec, side, fee);
    (b.venue, b.book.venue, b.book.cash) = (v(venue), v(venue), cash);
    b
}

fn view(b: FrozenBook) -> View {
    View::over(Arc::new(b))
}

struct Bench {
    core: Core,
    rec: Rec,
}

impl Bench {
    async fn new(name: &str) -> Bench {
        let dir = std::env::temp_dir().join(format!("arb-770-once-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Bench { core: sieve_common::core(&dir).await, rec: Rec::load(&format!("770-once-{name}")).await }
    }

    /// Стаканы сторон с их валютами.
    fn books(&self, buy: Cash, sell: Cash) -> Frozen {
        let (a, b) = (snap(&self.rec, "bingx", Side::Buy, buy), snap(&self.rec, "gate", Side::Sell, sell));
        Frozen { a: view(a), b: view(b), at: chrono::Utc::now(), decided: None }
    }

    fn cx(&self, buy: Cash, sell: Cash, unit: Option<Unit>) -> DirCtx {
        let mut cx = sieve_common::cx(&self.rec, Way::CexCex, d("0.0005"), d("1"));
        (cx.dir.sell_on, cx.b.venue) = (v("gate"), v("gate"));
        (cx.dir.buy_cash, cx.dir.sell_cash) = (buy, sell);
        cx.unit = unit;
        cx
    }

    async fn calc(&self, cx: &DirCtx, fz: &Frozen, q: &str) -> Result<Calc, Fail> {
        costs::evaluate_on(&self.core, cx, d(q), Some(fz)).await
    }

    /// Обе пары — ко вторым валютам, K задан.
    async fn second(&self, q: &str) -> Calc {
        let (a, b) = (named("USDC"), named("FDUSD"));
        let (cx, fz) = (self.cx(a.clone(), b.clone(), Some(unit("USDT", "0.5", "0.25"))), self.books(a, b));
        self.calc(&cx, &fz, q).await.unwrap()
    }

    /// Та же запись, где цены умножены рукой, а валюта одна: прежний расчёт без K.
    async fn by_hand(&self, q: &str) -> Calc {
        let mut fz = self.books(Cash::Base, Cash::Base);
        let times = |side, venue, k: &str| {
            let mut b = snap(&self.rec, venue, side, Cash::Base);
            b.book.bids.iter_mut().chain(&mut b.book.asks).for_each(|l| l.price *= d(k));
            view(b)
        };
        (fz.a, fz.b) = (times(Side::Buy, "bingx", "0.5"), times(Side::Sell, "gate", "0.25"));
        let mut cx = self.cx(Cash::Base, Cash::Base, None);
        for (pair, k) in [(&mut cx.pair_a, "0.5"), (&mut cx.pair_b, "0.25")] {
            let p = pair.as_mut().unwrap();
            (p.min_notional, p.max_notional) = (p.min_notional.map(|x| x * d(k)), p.max_notional.map(|x| x * d(k)));
        }
        self.calc(&cx, &fz, q).await.unwrap()
    }
}

/// Числа расчёта в валюте сети; последний знак Decimal зависит от порядка действий.
fn money(c: &Calc) -> Vec<String> {
    let r = |x: Decimal| x.round_dp(16).normalize().to_string();
    let mut out = vec![
        r(c.buy_avg), r(c.sell_avg), r(c.invested), r(c.proceeds), r(c.costs_usdt), r(c.profit_usd), r(c.profit_pct), r(c.spend_max), r(c.spend_fee),
        r(c.buy_worst.get()), r(c.arrive), r(c.sell_qty),
    ];
    out.extend(c.costs.iter().map(|l| format!("{:?} {} {} {:?}", l.kind, r(l.amount), l.asset, l.usdt.map(r))));
    out
}

const SIZES: [&str; 3] = ["3", "40", "700"];

/// № 1, 5: котировки, комиссии, затраты, бюджет и худшая цена обеих сторон — каждая через K своей биржи, один раз.
#[tokio::test]
async fn row_01_quote() {
    let b = Bench::new("row01").await;
    for q in SIZES {
        let (got, want) = (b.second(q).await, b.by_hand(q).await);
        assert_eq!(money(&got), money(&want), "{q}");
        assert!(got.costs.iter().all(|l| l.asset == "USDT" || l.asset == "CAKE"));
        // Сырое — рядом, каким его дала биржа.
        let raw = got.buy_quote.raw.as_deref().unwrap();
        assert_eq!((&raw.cash, raw.cur.as_str(), raw.costs[0].asset.as_str()), (&named("USDC"), "USDC", "USDC"));
        assert_eq!(raw.avg_price, snap(&b.rec, "bingx", Side::Buy, Cash::Base).price(d(q)).avg_price);
        assert_eq!(got.sell_quote.own_price().get(), snap(&b.rec, "gate", Side::Sell, Cash::Base).price(got.sell_qty).avg_price);
    }
}

/// № 5: в ордер, бронь и удержание — границы в валюте пары, из сырой котировки, а не из D.
#[tokio::test]
async fn row_05_order_bounds_are_raw() {
    let b = Bench::new("row05").await;
    for q in SIZES {
        let c = b.second(q).await;
        let (buy, sell) = (snap(&b.rec, "bingx", Side::Buy, Cash::Base), snap(&b.rec, "gate", Side::Sell, Cash::Base));
        let deepest = |f: &FrozenBook, side, q| arb::gateway::frozen::deepest(&f.book, side, q).unwrap();
        let worst = deepest(&buy, Side::Buy, d(q));
        let own = &c.cash.as_ref().expect("план денег").own;
        assert_eq!((own.buy_worst.get(), own.sell_worst.get()), (worst, deepest(&sell, Side::Sell, c.sell_qty)), "{q}");
        assert_eq!(c.own_buy_worst(), own.buy_worst);
        let raw = buy.price(d(q));
        let fee = costs::Calc::own_spend_fee(&c);
        assert_eq!(fee, arb::core::costs_types::quote_fee_at_worst(&raw, "USDT", worst));
        assert_eq!(c.own_spend_max(), d(q) * worst + fee);
        assert_eq!(c.buy_worst.get(), worst * d("0.5"));
    }
}

/// Д3 проекта: сеть на USDC, покупка за USDT, K(USDC) = 0,9990: списание 1001 USDT — это 1002,002 USDC бюджета.
#[tokio::test]
async fn d03_budget_is_1001_unit() {
    let mut b = Bench::new("d03").await;
    b.rec.asks = vec![PriceLevel { price: Decimal::ONE, qty: d("1000") }];
    b.rec.bids = vec![PriceLevel { price: d("1.02"), qty: d("100000") }];
    let mut u = unit("USDC", "0.9990", "1");
    u.base = mains(&[("bingx", "USDC"), ("gate", "USDC")]);
    let (a, s) = (named("USDT"), Cash::Base);
    let mut cx = b.cx(a.clone(), s.clone(), Some(u));
    cx.quote = vec!["USDC".into(), "USDC".into()];
    let mut fz = b.books(a, s.clone());
    let mut sell = snap(&b.rec, "gate", Side::Sell, s);
    sell.fee.asset = "USDC".into();
    fz.b = view(sell);
    let c = b.calc(&cx, &fz, "1000").await.unwrap();
    assert_eq!((c.own_spend_max(), c.own_buy_worst().get(), c.own_spend_fee()), (d("1001"), Decimal::ONE, Decimal::ONE));
    assert_eq!(c.spend_max.round_dp(6), d("1002.002002"));
    // Продажа — уже в валюте сети: K к ней не притрагивается.
    assert!(c.sell_quote.raw.is_none() && c.buy_quote.raw.is_some());
    assert_eq!(c.sell_avg, d("1.02"));
}

/// № 6: минимум суммы и коридор сверяются с ценой пары. Объём ровно у минимума проходит, на шаг меньше — нет; K больше и меньше единицы и
/// «некруглый» границу не двигают.
#[tokio::test]
async fn row_06_rules_and_band_are_raw() {
    let b = Bench::new("row06").await;
    let q = d("40");
    let (a, s) = (named("USDC"), named("FDUSD"));
    let fz = b.books(a.clone(), s.clone());
    let deepest = |venue: &str, side, q| arb::gateway::frozen::deepest(&snap(&b.rec, venue, side, Cash::Base).book, side, q).unwrap();
    let worst = deepest("bingx", Side::Buy, q);
    for k in ["0.5", "2", "0.9998", "1.0002", "0.333333", "1.7"] {
        let mut cx = b.cx(a.clone(), s.clone(), Some(unit("USDT", k, k)));
        let step = cx.pair_a.as_ref().unwrap().step_size;
        cx.pair_a.as_mut().unwrap().min_notional = Some(q * worst);
        b.calc(&cx, &fz, "40").await.unwrap_or_else(|e| panic!("K {k}: ровно минимум — {e:?}"));
        let less = b.calc(&cx, &fz, &(q - step).to_string()).await;
        assert!(matches!(&less, Err(Fail::TooSmall(t)) if t.contains("minNotional")), "K {k}: {:?}", less.map(|c| c.qty));
        // Продажа: минимум ровно на сумме ордера и на цент выше.
        cx.pair_a.as_mut().unwrap().min_notional = None;
        let c = b.calc(&cx, &fz, "40").await.unwrap();
        let sum = c.sell_qty * deepest("gate", Side::Sell, c.sell_qty);
        cx.pair_b.as_mut().unwrap().min_notional = Some(sum);
        b.calc(&cx, &fz, "40").await.unwrap_or_else(|e| panic!("K {k}: продажа ровно у минимума — {e:?}"));
        cx.pair_b.as_mut().unwrap().min_notional = Some(sum + d("0.00000001"));
        assert!(matches!(b.calc(&cx, &fz, "40").await, Err(Fail::TooSmall(_))), "K {k}");
        // Коридор: предел ровно на худшей цене, затем на волосок строже.
        cx.pair_b.as_mut().unwrap().min_notional = None;
        let hair = d("0.00000001");
        let band = |buy: Decimal| Some(Box::new(PriceBand { buy_max: Some(buy), note: "составлено".into(), ..Default::default() }));
        cx.band_a = band(worst);
        b.calc(&cx, &fz, "40").await.unwrap_or_else(|e| panic!("K {k}: цена в коридоре — {e:?}"));
        cx.band_a = band(worst - hair);
        assert!(matches!(b.calc(&cx, &fz, "40").await, Err(Fail::TooLarge(_))), "K {k}");
        cx.band_a = None;
        let low = deepest("gate", Side::Sell, c.sell_qty);
        let band = |sell: Decimal| Some(Box::new(PriceBand { sell_min: Some(sell), note: "составлено".into(), ..Default::default() }));
        cx.band_b = band(low);
        b.calc(&cx, &fz, "40").await.unwrap_or_else(|e| panic!("K {k}: продажа в коридоре — {e:?}"));
        cx.band_b = band(low + hair);
        assert!(matches!(b.calc(&cx, &fz, "40").await, Err(Fail::TooLarge(_))), "K {k}");
    }
}

/// № 7: снимок двери — уровни, котировка и её комиссия в валюте сети, сырой стакан рядом; второй перевод ничего не меняет.
#[tokio::test]
async fn row_07_snapshot() {
    let b = Bench::new("row07").await;
    let u = unit("USDT", "0.5", "0.25");
    let raw = snap(&b.rec, "bingx", Side::Buy, named("USDC"));
    let seen = view(raw.clone()).within(Some(&u)).unwrap();
    for seen in [seen.clone(), seen.within(Some(&u)).unwrap()] {
        let (own, unit) = (seen.own().unwrap(), seen.unit().unwrap());
        for side in [Side::Buy, Side::Sell] {
            assert!(!own.rows(side).is_empty());
            for (o, x) in own.rows(side).iter().zip(unit.rows(side)) {
                assert_eq!((x.price, x.qty), (o.price * d("0.5"), o.qty));
            }
        }
        assert_eq!(own.rows(Side::Buy), raw.book.asks);
        let (q, was) = (seen.price(d("40")).await.unwrap(), raw.price(d("40")));
        assert_eq!((q.avg_price, q.own_price().get()), (was.avg_price * d("0.5"), was.avg_price));
        assert_eq!((q.costs[0].amount, q.costs[0].asset.as_str()), (was.costs[0].amount * d("0.5"), "USDT"));
        assert_eq!(seen.raw().own().unwrap().rows(Side::Buy), raw.book.asks);
    }
    // Валюта пары и есть валюта сети — тот же стакан, не копия.
    let same = view(snap(&b.rec, "bingx", Side::Buy, Cash::Base)).within(Some(&u)).unwrap();
    assert!(std::ptr::eq(same.unit().unwrap().rows(Side::Buy), same.own().unwrap().rows(Side::Buy)));
}

/// О1 критика П4.1: снимок пары ко второй валюте без курсов не отдаёт ни котировки, ни стакана расчёта — где бы его ни спросили; цена пары
/// доступна под своим именем. Валюта пары и есть валюта сети — отдаёт без копии.
#[tokio::test]
async fn view_without_rates_is_refused() {
    let b = Bench::new("view").await;
    let u = unit("USDT", "0.5", "0.25");
    let raw = snap(&b.rec, "bingx", Side::Buy, named("USDC"));
    let bare = view(raw.clone());
    for x in [bare.clone(), bare.raw(), bare.clone().within(Some(&u)).unwrap().raw()] {
        assert_eq!(no_rate(x.price(d("40")).await), "bingx: сумма в чужой валюте (USDC) — в валюту сети не переведена");
        assert!(x.unit().is_none());
        assert_eq!(x.own().unwrap().rows(Side::Buy), raw.book.asks);
        let own = x.price_own(d("40")).await.unwrap();
        assert_eq!((own.avg_price, own.cash), (raw.price(d("40")).avg_price, named("USDC")));
    }
    // Сеть на USDC: пара к USDC — уже в валюте сети.
    let same = bare.within(Some(&unit("USDC", "0.5", "0.25"))).unwrap();
    assert_eq!(same.price(d("40")).await.unwrap().avg_price, raw.price(d("40")).avg_price);
    assert!(std::ptr::eq(same.unit().unwrap().rows(Side::Buy), same.own().unwrap().rows(Side::Buy)));
    // Валюта одна: ни отказа, ни перевода.
    let one = view(snap(&b.rec, "bingx", Side::Buy, Cash::Base));
    assert!(one.unit().is_some() && one.price(d("40")).await.unwrap().raw.is_none());
}

/// М4 критика П4.1: комиссия, которую биржа берёт третьей монетой (paid_in), и комиссия, названная в валюте сети у пары ко второй валюте.
#[tokio::test]
async fn row_02_fee_in_other_coin() {
    let b = Bench::new("fee").await;
    let with = |fee: &str, paid: Option<&str>, cash: Cash, k: &str| {
        let mut s = snap(&b.rec, "bingx", Side::Buy, cash);
        (s.fee.asset, s.fee.paid_in) = (fee.into(), paid.map(Into::into));
        s.book.asks.iter_mut().for_each(|l| l.price *= d(k));
        s
    };
    let sell = || view(snap(&b.rec, "gate", Side::Sell, Cash::Base));
    let calc = async |buy: FrozenBook, cash: Cash, unit| {
        let fz = Frozen { a: view(buy), b: sell(), at: chrono::Utc::now(), decided: None };
        let mut cx = b.cx(cash, Cash::Base, unit);
        cx.pair_a.as_mut().unwrap().min_notional = None;
        b.calc(&cx, &fz, "40").await.unwrap()
    };
    let u = || Some(unit("USDT", "0.5", "0.25"));
    // Платят KCS: сумма в USDC — через K один раз, монета оплаты на месте, в списание не входит.
    let got = calc(with("USDC", Some("KCS"), named("USDC"), "1"), named("USDC"), u()).await;
    let want = calc(with("USDT", Some("KCS"), Cash::Base, "0.5"), Cash::Base, None).await;
    assert_eq!(money(&got), money(&want));
    let fee = &got.buy_quote.costs[0];
    assert_eq!((fee.asset.as_str(), fee.paid_in.as_deref()), ("USDT", Some("KCS")));
    assert!(fee.amount > Decimal::ZERO && got.spend_fee.is_zero() && got.own_spend_fee().is_zero());
    // Комиссия уже в USDT: K к ней не притрагивается, хотя пара — к USDC; из USDC она не списывается.
    let raw = with("USDT", None, named("USDC"), "1");
    let got = calc(raw.clone(), named("USDC"), u()).await;
    let (fee, was) = (&got.buy_quote.costs[0], &raw.price(d("40")).costs[0]);
    assert_eq!((fee.amount, fee.asset.as_str()), (was.amount, "USDT"));
    assert!(got.own_spend_fee().is_zero() && got.spend_fee >= was.amount);
    let line = got.costs.iter().find(|l| l.asset == "USDT" && l.amount == was.amount).expect("строка затрат");
    assert_eq!(line.usdt, Some(was.amount));
}

/// М2 критика П4.1: у биржи без списка валют K не появится — причина называет её основную валюту, а не недостающий K.
#[tokio::test]
async fn unlisted_exchange_names_its_currency() {
    let b = Bench::new("m2").await;
    let mut u = unit("USDC", "1", "1");
    u.rates = Rates::new("USDC", Default::default());
    let raw = snap(&b.rec, "bingx", Side::Buy, Cash::Base).price(d("40"));
    let why = |u: &Unit| ask::quote_in(raw.clone(), Some(u)).unwrap_err();
    assert_eq!(why(&u), "нет K для USDC на BingX");
    let bare = Main { name: "USDT".into(), listed: false };
    u.base = Arc::new(HashMap::from([(v("bingx"), bare)]));
    assert_eq!(why(&u), "основная валюта биржи BingX — USDT, а не валюта сети USDC");
}

/// М6 критика П4.1: время перевода самого глубокого записанного стакана (MEXC, WKC, 2000 уровней в стороне) — печатается, предела нет.
#[test]
fn deep_book_within_time() {
    use std::io::Read;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/deep_books_2026-12-28/mexc_WKC_5000.json.gz");
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap()).read_to_string(&mut text).unwrap();
    let j: serde_json::Value = serde_json::from_str(&text).unwrap();
    let side = |name: &str| -> Vec<PriceLevel> {
        let rows = j[name].as_array().unwrap_or_else(|| panic!("нет {name}"));
        rows.iter().map(|r| PriceLevel { price: d(r[0].as_str().unwrap()), qty: d(r[1].as_str().unwrap()) }).collect()
    };
    let (bids, asks) = (side("bids"), side("asks"));
    let rows = bids.len() + asks.len();
    assert!(rows >= 2000, "{rows}");
    let at = chrono::Utc::now();
    let asset = Asset { ticker: "WKC".into(), chain: None, contract: None };
    let book = OrderBook { venue: v("bingx"), asset: asset.clone(), bids, asks, exchange_time: None, received_at: at, cash: named("USDC") };
    let fee = BookFee { rate: d("0.001"), per_coin: false, asset: "USDC".into(), paid_in: None };
    let raw = view(FrozenBook { venue: v("bingx"), asset, side: Side::Sell, book, fee, taken_at: at });
    let u = unit("USDT", "0.9998", "1");
    let mut took: Vec<_> = (0..200)
        .map(|_| {
            let (x, t) = (raw.clone(), std::time::Instant::now());
            let x = x.within(Some(&u)).unwrap();
            let t = t.elapsed();
            assert!(x.unit().is_some());
            t
        })
        .collect();
    took.sort();
    println!("View::within, {rows} уровней: медиана {:?}, худшее {:?}", took[100], took[199]);
}

/// № 7: отсев на приведённых стаканах — та же граница, что у прежнего расчёта на ценах, умноженных рукой, и не ниже прибыли ни в одной точке.
#[tokio::test]
async fn sieve_works_for_two_currencies() {
    let b = Bench::new("sieve").await;
    let (x, y) = (named("USDC"), named("FDUSD"));
    let u = unit("USDT", "0.5", "0.25");
    let (cx, fz) = (b.cx(x.clone(), y.clone(), Some(u.clone())), b.books(x, y));
    let (a, s) = (fz.a.clone().within(Some(&u)).unwrap(), fz.b.clone().within(Some(&u)).unwrap());
    let (qa, qs) = (a.price(d("1")).await.unwrap(), s.price(d("1")).await.unwrap());
    assert_ne!(a.unit().unwrap().rows(Side::Buy), fz.a.own().unwrap().rows(Side::Buy));
    let bound = assemble(
        &cx,
        &SideIn::Book { book: a.unit().unwrap(), sample: &qa, ticker: "CAKE" },
        &SideIn::Book { book: s.unit().unwrap(), sample: &qs, ticker: "CAKE" },
        None,
    )
    .expect("граница собирается");
    let mut seen = 0;
    for q in SIZES {
        let c = b.calc(&cx, &fz, q).await.unwrap();
        let (top, _) = bound.u_at(d(q)).unwrap();
        assert!(top >= c.profit_usd, "{q}: граница {top} < прибыли {}", c.profit_usd);
        // Граница — той же величины, а не в другой валюте: промах в K раз был бы больше всей выручки.
        assert!((top - c.profit_usd).abs() < c.proceeds * d("0.05"), "{q}: {top} и {}", c.profit_usd);
        seen += 1;
    }
    assert_eq!(seen, SIZES.len());
}

/// № 3, 4: лучшая цена из памяти рынка — в валюте сети, у каждой биржи свой K; нет K — цены нет.
#[tokio::test]
async fn row_04_best() {
    let b = Bench::new("row04").await;
    let mut m = arb::core::market_state::MarketState::default();
    for venue in ["bingx", "gate"] {
        m.apply(MarketEvent::Book(snap(&b.rec, venue, Side::Buy, named("USDC")).book));
    }
    let u = unit("USDT", "0.5", "0.25");
    let best = |venue: &str, u| ask::unit_best(&m, &v(venue), "CAKE", &named("USDC"), Side::Buy, u).map(UnitPx::get);
    let raw = b.rec.asks[0].price;
    assert_eq!((best("bingx", Some(&u)), best("gate", Some(&u))), (Some(raw * d("0.5")), Some(raw * d("0.25"))));
    assert_eq!(best("bingx", None), None, "курсов нет — чужую валюту за свою не выдаём");
    let empty = Unit { rates: Rates::new("USDT", Default::default()), base: u.base.clone() };
    assert_eq!(best("bingx", Some(&empty)), None);
    assert_eq!(ask::own_best(&m, &v("bingx"), "CAKE", &named("USDC"), Side::Buy).unwrap().get(), raw);
}

/// К23: второй перевод — та же котировка, байт в байт.
#[tokio::test]
async fn twice_is_identity() {
    let b = Bench::new("twice").await;
    for (cash, u) in [(named("USDC"), unit("USDT", "0.5", "0.25")), (Cash::Base, unit("USDC", "0.5", "0.25"))] {
        let raw = snap(&b.rec, "bingx", Side::Buy, cash).price(d("40"));
        let once = ask::quote_in(raw.clone(), Some(&u)).unwrap();
        assert_ne!(once.avg_price, raw.avg_price);
        let text = |q: &Quote| serde_json::to_string(q).unwrap();
        assert_eq!(text(&ask::quote_in(once.clone(), Some(&u)).unwrap()), text(&once));
    }
    // Расчёт по уже переведённому снимку — тот же, что по сырому.
    let (x, y) = (named("USDC"), named("FDUSD"));
    let u = unit("USDT", "0.5", "0.25");
    let (cx, mut fz) = (b.cx(x.clone(), y.clone(), Some(u.clone())), b.books(x, y));
    let first = b.calc(&cx, &fz, "40").await.unwrap();
    (fz.a, fz.b) = (fz.a.within(Some(&u)).unwrap(), fz.b.within(Some(&u)).unwrap());
    assert_eq!(money(&b.calc(&cx, &fz, "40").await.unwrap()), money(&first));
}

/// Основная валюта площадки не задана: подписать переведённое нечем — отказ у котировки, снимка и лучшей цены, а не выдуманная подпись.
#[tokio::test]
async fn unset_main_currency_is_refused() {
    let b = Bench::new("unset").await;
    let u = unit("USDT", "0.5", "0.25");
    let u = Unit { rates: u.rates, base: mains(&[("gate", "USDT")]) };
    for cash in [named("USDC"), Cash::Base] {
        let raw = snap(&b.rec, "bingx", Side::Buy, cash);
        for e in [ask::quote_in(raw.price(d("40")), Some(&u)).err(), view(raw).within(Some(&u)).err()] {
            assert_eq!(e.as_deref(), Some("нет K для основной валюты на BingX"));
        }
    }
    let (x, y) = (named("USDC"), named("FDUSD"));
    let e = b.calc(&b.cx(x.clone(), y.clone(), Some(u)), &b.books(x, y), "40").await.err();
    assert!(matches!(&e, Some(Fail::Stop(t)) if t.contains("нет K для основной валюты")), "{e:?}");
}

/// К23: сумма в чужой валюте не сходит за свою ни в котировке, ни в расчёте; нет K — причина с биржей и валютой.
#[tokio::test]
async fn never_is_refused() {
    let b = Bench::new("never").await;
    let (x, y) = (named("USDC"), named("FDUSD"));
    let fz = b.books(x.clone(), y.clone());
    let e = b.calc(&b.cx(x.clone(), y.clone(), None), &fz, "40").await.err();
    assert!(matches!(&e, Some(Fail::Stop(t)) if t.contains("сумма в чужой валюте (USDC)")), "{e:?}");
    // Продажа — тоже: покупка за основную, продажа за вторую.
    let half = b.books(Cash::Base, y.clone());
    let e = b.calc(&b.cx(Cash::Base, y.clone(), None), &half, "40").await.err();
    assert!(matches!(&e, Some(Fail::Stop(t)) if t.contains("сумма в чужой валюте (FDUSD)")), "{e:?}");
    let empty = Unit { rates: Rates::new("USDT", Default::default()), base: unit("USDT", "1", "1").base };
    let e = b.calc(&b.cx(x, y, Some(empty)), &fz, "40").await.err();
    assert!(matches!(&e, Some(Fail::Stop(t)) if t.contains("нет K для USDC на BingX")), "{e:?}");
}

/// № 18: цена газа для чаевых и прошлых оплат канала — по книгам всех валют биржи, через её K. Бот Base (валюта сети USDC), ETH на bingx — только к USDT:
/// раньше такой книги не видели, и бюджета чаевых не было.
#[test]
fn row_18_tips() {
    use multicur_cases_common::{BASE, Desk, big};
    big(async {
        for (list, k) in [(&["USDT", "USDC"][..], Some(d("0.9990"))), (&[], None)] {
            let t = Desk::new(&format!("row18-{}", list.len()), BASE, "USDT", list).await;
            let at = arb::settings::scope::Scope::Venue("base_dex".into());
            t533_common::set(&t.core, "send.buy_tip_share_pct", at.clone(), serde_json::json!("50")).await;
            t533_common::set(&t.core, "feed.stale_after_ms", at, serde_json::json!(600_000)).await;
            let way = t.way(("base_dex", ""), ("bingx", "USDT"));
            // 1 USDT на bingx = 1 / 0,9990 USDC.
            let want = k.map(|k| d("2500") * (Decimal::ONE / k));
            let now = chrono::Utc::now();
            let got = arb::core::tip_budget::admitted(&t.core, &way.buy_on, &way, d("1000"), d("8"), now, Some((Side::Buy, d("1000"))));
            assert_eq!(got.map(|b| b.native_usdt.unwrap().round_dp(12)), want.map(|x| x.round_dp(12)), "{list:?}");
            let paid = arb::core::gas_cash::price(&t.core, "ETH", "USDC", d("0.002"));
            assert_eq!(paid.map(|x| x.round_dp(12)), want.map(|x| x.round_dp(12)), "{list:?}");
            // Валюта пары и есть валюта сети — книга как была, без K.
            assert_eq!(arb::core::gas_cash::price(&t.core, "ETH", "USDT", d("0.002")), Some(d("2500")));
        }
    });
}

/// № 19: граница цены покупки на DEX. Покупка — за валюту сети, выручка второй пары в план уже вошла через K: граница та же, что у такого же плана в одной
/// валюте, и в ордер идёт в валюте сети.
#[test]
fn row_19_buy_bound() {
    use arb::core::{buy_bound, buy_bound_read, ledger};
    use multicur_cases_common::{BSC, Desk, X, big};
    big(async {
        let t = Desk::new("row19", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.price("bsc_dex", X, "USDT", "1");
        t.price("mexc", X, "USDC", "1.0200");
        t.price("mexc", X, "USDT", "1.0100");
        t.price("bsc_dex", "USDC", "USDT", "0.9990");
        let at = arb::settings::scope::Scope::Venue("bsc_dex".into());
        t533_common::set(&t.core, buy_bound::MAX, at, serde_json::json!("20")).await;
        let way = t.way(("bsc_dex", ""), ("mexc", "USDC"));
        let plan = t.plan(&way, "1000").await;
        assert_eq!(plan.proceeds, plan.sell_qty * d("1.0200") * d("0.9980"));
        let bound = |c: &Calc| {
            let deal = ledger::open(&t.core, &c.direction, serde_json::Value::Null, Decimal::ZERO, None);
            let o = buy_bound_read::order(&t.core, &deal, c, d("5000"), Some(d("5000"))).unwrap();
            (o.worst.expect("граница").get(), o.mark.expect("признак").model.proceeds)
        };
        let mut plain = plan.clone();
        (plain.cash, plain.sell_quote.raw, plain.direction.sell_cash) = (None, None, Cash::Base);
        let got = bound(&plan);
        assert_eq!(got, bound(&plain));
        assert!(got.0 > plan.buy_avg && got.1 == plan.proceeds, "{got:?}");
    });
}

/// № 20: наименьший выход повторной продажи на DEX — в валюте продажи: выручка сделки, пересчитанная по K входа, ровно на пороге. Продажа за валюту сети — прежнее число.
#[test]
fn row_20_floor() {
    use arb::core::deal_cash;
    use arb::core::remeasure::{Guard, floor, of_at};
    use multicur_cases_common::{BSC, Desk, X, big};
    big(async {
        let t = Desk::new("row20", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDC", "1");
        t.price("bsc_dex", X, "USDC", "1.0110");
        let way = t.way(("mexc", "USDC"), ("bsc_dex", ""));
        let arb::core::profit::Verdict::Accept(plan) = arb::core::profit::decide(&t.core, &way, &arb::core::dry::Mode::Live).await else { panic!("план есть") };
        let mut deal = arb::core::ledger::open(&t.core, &way, serde_json::Value::Null, Decimal::ZERO, None);
        (deal.at, deal.qty, deal.invested, deal.spent) = (way.sell_on.clone(), d("998"), d("998"), d("1"));
        // Выручка и чистыми — в валюте сети, как их отдаёт дверь.
        let (gross, value, g) = (d("1006.96"), d("1006.9"), Guard::MaxLoss(Decimal::ZERO));
        let plain = of_at(&t.core, &deal, value, gross, g).await.unwrap().floor;
        assert_eq!(Some(plain), floor(&deal, value, gross, g));
        assert_eq!(plain, d("999.06"), "вложено 998 + потрачено 1 + газ 0,06");
        deal.cash = deal_cash::entry(&t.core, &way, &plan).unwrap();
        // Котировка продажи за USDC; своих курсов не помнит — берутся курсы сделки.
        let mut q = plan.sell_quote.clone();
        let raw = arb::core::types::RawQuote { cash: deal_cash::sold_at(&deal), avg_price: q.avg_price, cur: "USDC".into(), costs: vec![], unit: None, why: None, home: None };
        (q.venue, q.raw) = (way.sell_on.clone(), Some(Box::new(raw)));
        let bound = async |deal: &arb::core::deal::Deal| deal_cash::floor_in_pair(&t.core, deal, &q, of_at(&t.core, deal, value, gross, g).await);
        let sold = bound(&deal).await.unwrap().unwrap().floor;
        assert_eq!((sold * d("0.9980")).round_dp(12), plain, "в USDC по K биржи покупки: {sold}");
        // K в снимке нет — границу не перевести: ордера не будет.
        deal.cash.as_mut().unwrap().k.clear();
        assert!(bound(&deal).await.unwrap_err().starts_with("курсы сделки не записаны (USDC на "));
    });
}

/// Подсказка объёма: строки стакана второй пары — в валюте сети, по K своей биржи; пара к валюте сети — как в памяти; нет K — подсказки нет.
#[tokio::test]
async fn hint_rows_are_in_net_currency() {
    let b = Bench::new("hint").await;
    let (mut rows, mut ticker) = (vec![], String::new());
    for cash in [Cash::Base, named("USDC")] {
        let book = snap(&b.rec, "gate", Side::Sell, cash).book;
        (rows, ticker) = (book.bids.clone(), book.asset.ticker.clone());
        b.core.inner.market.write().unwrap().apply(MarketEvent::Book(book));
    }
    let m = b.core.inner.market.read().unwrap();
    let ask = |cash: &Cash, u: Option<&Unit>| ask::unit_rows(&m, &v("gate"), &ticker, cash, Side::Sell, 3, u);
    let u = unit("USDT", "0.5", "0.25");
    assert!(rows.len() > 3);
    let want = |k: &str| rows[..3].iter().map(|x| (x.price * d(k), x.qty)).collect::<Vec<_>>();
    let got = |r: Option<Vec<PriceLevel>>| r.unwrap().into_iter().map(|x| (x.price, x.qty)).collect::<Vec<_>>();
    assert_eq!(got(ask(&named("USDC"), Some(&u))), want("0.25"));
    assert_eq!((got(ask(&Cash::Base, Some(&u))), got(ask(&Cash::Base, None))), (want("1"), want("1")));
    assert!(ask(&named("USDC"), None).is_none(), "курсов нет");
    assert!(ask(&named("EUR"), Some(&u)).is_none(), "стакана нет");
}
