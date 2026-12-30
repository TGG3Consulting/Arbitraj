//! Файл: tests/ride_680_common/search.rs
//! Что делает: подбор объёма докупки на стенде решения 680: A — записанный стакан BingX CAKE (tests/size_common), B —
//! настоящий ride_quote::sell_after на записанных пулах после `off` монет «идущей сделки». Подбор — size_search::search ядра:
//! короб и пачки точек ставит он сам. Количество `off` — параметр проверки, не данные сделки.
//! Кто вызывает: tests/ride_pair_680.rs, tests/ride_pair_stack_680.rs.
//! От чего зависит: tests/ride_680_common/mod.rs, tests/size_common, arb::core::{costs, size_search, ride_quote}.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use rust_decimal::Decimal;

use arb::core::convert::Rates;
use arb::core::costs::{self, Calc, Live, Source};
use arb::core::dirctx::DirCtx;
use arb::core::frozen::Frozen;
use arb::core::registry::Presence;
use arb::core::ride_quote::sell_after;
use arb::core::size::{Curve, Fail, Found, Point};
use arb::core::size_search::search;
use arb::core::types::{Asset, Cost, Direction, OrderBook, Quote, Side, VenueId};
use arb::gateway::frozen::{BookFee, FrozenBook};

use crate::ride_680_common::{Stand, d};
use crate::size_common::curve::Dir;
use crate::size_common::{self, Rec};

/// Источник: покупка — снимок стакана, продажа — sell_after.
struct Src<'a> {
    live: Live<'a>,
    st: &'a Stand,
    off: Decimal,
}

impl Source for Src<'_> {
    async fn quote(&self, dd: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        if !sell {
            return self.live.quote(dd, false, qty).await;
        }
        let mut q = sell_after(&self.st.core, &self.st.dir, qty, self.off).await?;
        // Курса BNB у стенда нет: газ (вне цены) не считается — одинаково в обоих порядках (как bsc_dex_quote_fills.rs).
        q.costs.retain(|c| c.in_price);
        Ok(q)
    }

    fn worst(&self, dd: &Direction, sell: bool, qty: Decimal, avg: Decimal) -> Result<arb::core::types::OwnPx, Fail> {
        // У DEX пары нет — пределов ордера нет; худшая цена продажи на выбор не влияет.
        if sell { Ok(arb::core::types::OwnPx::for_test(avg)) } else { self.live.worst(dd, false, qty, avg) }
    }

    async fn withdraw(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.live.withdraw(cx, amount).await
    }

    async fn ret(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.live.ret(cx, amount).await
    }

    async fn rates(&self, cx: &DirCtx, coin: &str, price: Decimal, must: &[Cost]) -> Result<Rates, Fail> {
        self.live.rates(cx, coin, price, must).await
    }
}

struct C<'a> {
    cx: &'a DirCtx,
    src: &'a Src<'a>,
    budget: Decimal,
}

impl C<'_> {
    async fn eval(&self, qty: Decimal) -> Result<Point<Calc>, Fail> {
        let c = costs::evaluate_capped(self.cx, qty, self.src, Some(self.budget)).await?;
        Ok(Point { qty, invested: c.spend_max, arrive: c.arrive, profit: c.profit_usd, data: c })
    }
}

#[async_trait]
impl Curve for C<'_> {
    type Data = Calc;

    async fn at(&mut self, qty: Decimal) -> Result<Point<Calc>, Fail> {
        self.eval(qty).await
    }

    /// Пачка точек одновременно — как CoreCurve::batch.
    async fn batch(&mut self, qtys: Vec<Decimal>) -> Vec<Result<Point<Calc>, Fail>> {
        let me = &*self;
        futures_util::future::join_all(qtys.into_iter().map(|q| me.eval(q))).await
    }
}

fn asset(contract: alloy_primitives::Address, ticker: &str) -> Asset {
    Asset { chain: None, ticker: ticker.into(), contract: Some(contract) }
}

/// Контекст bingx → bsc_dex на записанных правилах пары и сети BingX, h = 0,7.
fn cx(rec: &Rec) -> DirCtx {
    let p = |v: &str, info| Presence {
        venue: VenueId(v.into()),
        ticker: "CAKE".into(),
        network: Some("BEP20".into()),
        can_receive: true,
        can_send: true,
        can_buy: true,
        can_sell: true,
        excluded: vec![],
        info,
        via: None,
        more: vec![],
        base_off: vec![],
    };
    DirCtx {
        units_b_per_a: Default::default(),
        dir: Direction {
            asset: asset(size_common::CAKE, "CAKE"),
            buy_on: VenueId("bingx".into()),
            sell_on: VenueId("bsc_dex".into()),
            buy_cash: arb::core::types::Cash::Base,
            sell_cash: arb::core::types::Cash::Base,
        },
        a: p("bingx", Some(rec.net.clone())),
        b: p("bsc_dex", None),
        net_a: "BEP20".into(),
        net_b: "BEP20".into(),
        quote: vec!["USDT".into(), "USDT".into()],
        usdt: asset(size_common::USDT, "USDT"),
        cex: vec![],
        sigma: d("0.0005"),
        transit_s: d("20"),
        k: d("1"),
        h: d("0.7"),
        closure_share: None,
        keep: arb::core::reserve::keep_of(d("1"), d("0.0005"), d("20")),
        sigma_check: None,
        return_per_trade: false,
        pair_a: Some(rec.pair.clone()),
        pair_b: None,
        cash: None,
        usdt_b: None,
        transfer_tax: Some(Decimal::ZERO),
        sell_max: None,
        band_a: None,
        band_b: None,
        unit: None,
    }
}

/// Снимок стакана BingX (покупка — комиссия taker 0,1 % в монете — параметр проверки).
fn book(rec: &Rec) -> FrozenBook {
    let (venue, coin, now) = (VenueId("bingx".into()), asset(size_common::CAKE, "CAKE"), Utc::now());
    FrozenBook {
        venue: venue.clone(),
        asset: coin.clone(),
        side: Side::Buy,
        book: OrderBook {
            venue,
            asset: coin,
            bids: rec.bids.clone(),
            asks: rec.asks.clone(),
            exchange_time: None,
            received_at: now,
            cash: arb::core::types::Cash::Base,
        },
        fee: BookFee { rate: d("0.001"), per_coin: true, asset: "CAKE".into(), paid_in: None },
        taken_at: now,
    }
}

/// Подбор объёма целиком. Принимает: стенд, запись BingX, бюджет, монеты впереди, точек за раз. Ошибки: как у search.
pub async fn run(st: &Stand, rec: &Rec, budget: Decimal, off: Decimal, points: u32) -> Result<Found<Calc>, Fail> {
    let cx = cx(rec);
    let side = arb::core::ask::View::over(Arc::new(book(rec)));
    let fz = Frozen { a: side.clone(), b: side, at: Utc::now(), decided: None };
    let src = Src { live: Live { core: &st.core, src: Some(&fz) }, st, off };
    let mut p = size_common::params(rec, Dir::BingxToDex, budget);
    p.par_points = points;
    p.reuse = true;
    search(&mut C { cx: &cx, src: &src, budget }, &p).await
}
