//! Файл: tests/multicur_two_common/mod.rs
//! Что делает: решение 770 — стенд покупки (tests/multicur_guard_common), где у обеих бирж по две пары монеты: к USDT и к USDC; K — число
//! человека. Пары ко второй валюте СОСТАВЛЕНЫ: цены те же, что у основных.
//! Кто вызывает: tests/multicur_k_path_770.rs, tests/multicur_directions_770.rs.
//! От чего зависит: tests/{deod_661,multicur_guard}_common, arb::core.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use arb::core::cash_rate_job;
use arb::core::costs::{self, Calc};
use arb::core::dirctx::DirCtx;
use arb::core::registry::PairSide;
use arb::core::signal::{Prices, SpreadView};
use arb::core::tick_plan::Run;
use arb::core::types::*;
use arb::core::{Core, evaluate};
use arb::gateway::events::MarketEvent;
use serde_json::json;

use crate::deod_661_common::{COIN, asset, d, pair, v};
use crate::multicur_guard_common::{Desk, desk, shim, way};

pub fn usdc() -> Cash {
    Cash::Named("USDC".into())
}

/// Направление стенда с валютами пар.
pub fn ways(buy: Cash, sell: Cash) -> Direction {
    Direction { buy_cash: buy, sell_cash: sell, ..way() }
}

pub const BASE: Cash = Cash::Base;

pub async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..500 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}");
}

pub struct Two {
    pub d1: Desk,
}

impl Two {
    pub fn core(&self) -> &Core {
        &self.d1.r.s.core
    }

    /// Обе биржи — со списком USDT, USDC и числом человека.
    pub async fn new(name: &str) -> Two {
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

    pub async fn k(&self, bingx: &str, poloniex: &str) {
        for (x, k) in [("bingx", bingx), ("poloniex", poloniex)] {
            self.d1.r.s.set("venue.quote_k", Some(x), json!([format!("USDC {k}")])).await;
        }
        let have = |x: &str, k: &str| self.core().inner.cash_rates.all().get(&v(x)).and_then(|m| m.get("USDC")).is_some_and(|r| r.k == d(k));
        until("K", || have("bingx", bingx) && have("poloniex", poloniex)).await;
    }

    /// Пары к обеим валютам: стаканы стенда, правила с минимумом суммы `min`.
    pub fn market(&self, min: &str) {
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
    pub fn steady(&self) {
        let last = chrono::Utc::now() + chrono::Duration::hours(1);
        let mut vol = self.core().inner.vol.lock().unwrap();
        for i in 0..60 {
            let p = if i % 2 == 0 { d("0.0078") } else { d("0.0078234") };
            let at = last - chrono::Duration::seconds(590 - i * 10);
            vol.sample(&v("poloniex"), &asset(), &usdc(), Side::Sell, &v("bingx"), p, at, Some(60));
        }
    }

    /// Стаканы пар к основной валюте пусты: у монеты осталась одна пара — ко второй.
    pub fn only_second(&self) {
        for shop in [&self.d1.r.s.bingx, &self.d1.r.s.polo] {
            let mut b = shop.full(&asset(), Side::Sell).book;
            b.bids.clear();
            self.core().inner.market.write().unwrap().apply(MarketEvent::Book(b));
        }
    }

    /// Монета есть и на DEX.
    pub fn with_dex(&self) {
        self.d1.r.s.coins(true, &["bingx", "poloniex", "bsc_dex"]);
        self.coins();
    }

    /// Второй пары у монеты нет.
    pub fn only_main(&self) {
        let mut coins = self.core().inner.coins.write().unwrap();
        let mut rows = coins.live.as_ref().clone();
        rows.iter_mut().flat_map(|c| c.presence.iter_mut()).for_each(|p| p.more.clear());
        coins.live = Arc::new(rows);
    }

    /// Вторая пара монеты на обеих биржах открыта.
    pub fn coins(&self) {
        let mut coins = self.core().inner.coins.write().unwrap();
        let mut rows = coins.live.as_ref().clone();
        for p in rows.iter_mut().flat_map(|c| c.presence.iter_mut()).filter(|p| p.info.is_some()) {
            p.more = vec![PairSide { cash: usdc(), can_buy: true, can_sell: true, excluded: vec![] }];
        }
        coins.live = Arc::new(rows);
    }

    /// Проход монеты по площадкам.
    pub async fn eval(&self, venues: &[&str]) {
        let run = Run { venues: venues.iter().map(|x| v(x)).collect(), ..Default::default() };
        evaluate::evaluate(self.core(), &asset(), &run, chrono::Utc::now()).await;
    }

    /// Строка «Живого экрана» направления после последнего прохода.
    pub fn view(&self, dir: &Direction) -> SpreadView {
        let all = self.core().inner.spreads.read().unwrap().clone();
        all.get(dir).unwrap_or_else(|| panic!("нет строки {dir:?}")).clone()
    }

    /// Проход монеты: цены направления.
    pub async fn pass(&self, dir: &Direction) -> Prices {
        self.eval(&["bingx", "poloniex"]).await;
        let view = self.view(dir);
        view.prices.unwrap_or_else(|| panic!("{:?}", view.state))
    }

    pub fn cx(&self, dir: &Direction) -> DirCtx {
        DirCtx::build(self.core(), dir).unwrap()
    }

    pub async fn calc(&self, dir: &Direction, qty: &str) -> Calc {
        costs::evaluate(self.core(), &self.cx(dir), d(qty)).await.unwrap()
    }
}
