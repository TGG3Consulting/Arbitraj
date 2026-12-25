//! Файл: tests/size_bounds_rules_644/eth.rs
//! Что делает: источник расчёта для кандидатов записи Т11 (Ethereum): DEX — котировки адаптера по записанным пулам. Стакана
//! биржи в записи Т11 нет, поэтому биржа — записанный стакан и правила пары CAKE, приведённые к цене монеты (scale):
//! форма уровней настоящая, монета — не та. Затраты газа — как у tests/size_common/cost_recording.rs.
//! Кто вызывает: tests/size_bounds_rules_644.rs.
//! От чего зависит: tests/{cands_common, upper_common, size_common}, arb::venues::bsc_dex::quote.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use alloy_primitives::U256;
use arb::core::convert::Rates;
use arb::core::costs::{Live, Source};
use arb::core::costs_quote::classify;
use arb::core::dirctx::DirCtx;
use arb::core::size::Fail;
use arb::core::types::{Cost, CostKind, Direction, Quote, Side};
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::via::Via;
use arb::venues::bsc_dex::quote::{direct_route, smart_quote};
use rust_decimal::Decimal;

use crate::cands_common::Cand;
use crate::cost_recording::Gas;
use crate::size_common::{Rec, d};
use crate::upper_common::zero;

/// Лучшая котировка адаптера на объём: один маршрут или деление по пулам. Ошибки: как у ядра (classify).
async fn best(c: &Cand, side: Side, qty: Decimal) -> Result<Quote, Fail> {
    let q = c.parts.quoting();
    let (t, asset, w) = (zero(), c.pair.asset(), c.pair);
    let dec = |m: Mid| q.tokens.decimals_known(m.address).map(|x| (m, x));
    let mids: Vec<(Mid, u8)> = q.mids.active(&q.ctx).into_iter().filter_map(dec).collect();
    let names = Names {
        usdt: (w.cash.0, "USDT"),
        coin: (w.coin.0, "CAKE"),
        mids: &q.mids,
        gas: "BNB",
    };
    let v = Via {
        q: &q,
        coin: w.coin.0,
        usdt: w.cash.0,
        side,
        taxes: &t,
        coin_dec: w.coin.1,
        usdt_dec: w.cash.1,
    };
    let own = q.reg.by_pair(w.coin.0, w.cash.0);
    let (gas, keep) = (U256::from(1_000_000_000u64), |_: &Entry| true);
    let one = direct_route::quote(&v, &names, &asset, qty, own.clone(), &mids, &keep, gas).await;
    let many = smart_quote::quote(&v, &names, &asset, qty, own, &mids, gas).await;
    match (one, many) {
        (Ok(a), Ok(b)) if (a.avg_price >= b.avg_price) == (side == Side::Sell) => Ok(a),
        (_, Ok(b)) => Ok(b),
        (Ok(a), Err(_)) => Ok(a),
        (Err(e), Err(_)) => Err(classify("bsc_dex", &e)),
    }
}

/// Цена монеты кандидата: продажа первого объёма записи, на который есть путь.
pub async fn price(c: &Cand) -> Decimal {
    for qty in &c.sizes {
        if let Ok(q) = best(c, Side::Sell, *qty).await {
            return q.avg_price;
        }
    }
    panic!("пулы записи не дали ни одной котировки");
}

/// Стакан, правила пары и сеть записи CAKE — в монетах с ценой `price`.
pub fn scale(rec: &mut Rec, price: Decimal) {
    let k = price / rec.asks[0].price;
    for l in rec.asks.iter_mut().chain(rec.bids.iter_mut()) {
        l.price *= k;
        l.qty /= k;
    }
    let less = |x: &mut Option<Decimal>| *x = x.map(|v| v / k);
    let (p, n) = (&mut rec.pair, &mut rec.net);
    // Шаг количества — как у живых кандидатов записи.
    p.step_size = d("0.01");
    for x in [&mut p.min_qty, &mut p.max_qty] {
        less(x);
    }
    for x in [
        &mut n.withdraw_fee,
        &mut n.withdraw_min,
        &mut n.withdraw_max,
        &mut n.deposit_min,
    ] {
        less(x);
    }
}

pub struct Eth<'a> {
    pub live: Live<'a>,
    pub cand: &'a Cand,
    pub gas: &'a Gas,
    /// На DEX продажа (иначе покупка).
    pub sells: bool,
    /// Котировка объёма — одна на оба подбора: так сцена неподвижна, а тест быстрее.
    pub memo: Mutex<HashMap<Decimal, Result<Quote, Fail>>>,
    pub asked: AtomicU32,
}

impl Eth<'_> {
    async fn dex(&self, qty: Decimal) -> Result<Quote, Fail> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        if let Some(q) = self.memo.lock().unwrap().get(&qty) {
            return q.clone();
        }
        let side = if self.sells { Side::Sell } else { Side::Buy };
        let q = best(self.cand, side, qty).await;
        self.memo.lock().unwrap().insert(qty, q.clone());
        q
    }

    fn transfer(&self) -> Vec<Cost> {
        let gas = self.gas.transfer;
        vec![Cost::new(CostKind::TransferGas, gas, "BNB", false)]
    }
}

impl Source for Eth<'_> {
    async fn quote(&self, dir: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        if sell == self.sells {
            return self.dex(qty).await;
        }
        self.live.quote(dir, sell, qty).await
    }

    fn worst(
        &self,
        dir: &Direction,
        sell: bool,
        qty: Decimal,
        avg: Decimal,
    ) -> Result<Decimal, Fail> {
        if sell == self.sells {
            let slip = d("0.005");
            return Ok(avg * if sell { d("1") - slip } else { d("1") + slip });
        }
        self.live.worst(dir, sell, qty, avg)
    }

    async fn withdraw(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        if self.sells {
            return self.live.withdraw(cx, amount).await;
        }
        Ok(self.transfer())
    }

    async fn ret(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        if self.sells {
            return Ok(self.transfer());
        }
        self.live.ret(cx, amount).await
    }

    async fn rates(
        &self,
        cx: &DirCtx,
        coin: &str,
        price: Decimal,
        _must: &[Cost],
    ) -> Result<Rates, Fail> {
        Ok(Rates {
            quote: cx.quote.clone(),
            coin: coin.into(),
            coin_price: price,
            prices: HashMap::from([("BNB".into(), self.gas.bnb_usdt)]),
        })
    }
}
