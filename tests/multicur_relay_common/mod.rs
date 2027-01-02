//! Файл: tests/multicur_relay_common/mod.rs
//! Что делает: решение 770 — стенд перегона в двух валютах: монеты лежат на bingx, третья площадка — poloniex; у обеих монета торгуется к USDT и к USDC, у каждой пары свой стакан. Перевод
//! исполняется (tests/exec_range_common, комиссия вывода 33 монеты). Цены и K СОСТАВЛЕНЫ; снимок валют сделки ставит тест: вход за вторую валюту до пакета П7.5 закрыт.
//! Кто вызывает: tests/multicur_relay_770.rs. От чего зависит: tests/{deod_661,exec_range}_common, arb::core, arb::gateway.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use arb::core::cash_rate_job;
use arb::core::deal::Deal;
use arb::core::deal_cash::{DealCash, Goes, Rate};
use arb::core::registry::PairSide;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::GatewayResult;
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::{mpsc, oneshot};

use crate::deod_661_common::shop::{Bids, Shop, State};
use crate::deod_661_common::{COIN, asset, d, pair, v};
use crate::exec_range_common::lane::Lane;
use crate::exec_range_common::{Range, range};

pub const BASE: Cash = Cash::Base;
pub const QTY: &str = "9000";

pub fn usdc() -> Cash {
    Cash::Named("USDC".into())
}

fn contract(cur: &str) -> Address {
    Address::repeat_byte(if cur == "USDT" { 0xaa } else { 0xcc })
}

/// Вопрос о стакане пришёл (первый конец) и ждёт разрешения (второй).
type Gate = Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>;

/// Во что обойдётся перевод: (что везут, валюта затраты, сколько). None — ничего.
type Toll = Option<(&'static str, &'static str, Decimal)>;

/// Площадка стенда со второй парой монеты.
#[derive(Clone)]
pub struct Mix {
    lane: Lane,
    pub second: Shop,
    /// Сколько раз спросили, во что обойдётся перевод с кошелька.
    asked: Arc<Mutex<usize>>,
    gate: Arc<Mutex<Gate>>,
    /// Почём продают USDC за USDT (пара обмена). None — пары нет.
    swap: Arc<Mutex<Option<Decimal>>>,
    /// Цена перевода с этой площадки DEX.
    pub toll: Arc<Mutex<Toll>>,
    /// Вывод закрыт биржей до этого мига.
    shut: Arc<Mutex<Option<Instant>>>,
}

impl Mix {
    fn shop(&self, c: &Cash) -> &Shop {
        if c.is_base() { &self.lane.shop } else { &self.second }
    }
}

#[async_trait::async_trait]
impl Venue for Mix {
    fn id(&self) -> VenueId {
        self.lane.id()
    }
    fn kind(&self) -> VenueKind {
        self.lane.kind()
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, a: &Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        let mut b = self.shop(a.cash()).frozen(a.asset(), side);
        b.book.cash = a.cash().clone();
        if let Some(next) = self.second.0.after_quote.lock().unwrap().pop_front() {
            *self.second.0.bids.lock().unwrap() = next;
        }
        Ok(b.price(qty))
    }
    async fn quote_snapshot(&self, a: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        if let (Some(price), "USDC") = (*self.swap.lock().unwrap(), a.asset().ticker.as_str()) {
            let mut b = self.lane.shop.frozen(a.asset(), side);
            (b.book.bids, b.book.asks) = (vec![], vec![PriceLevel { price, qty: Decimal::from(1_000_000) }]);
            return Ok(Arc::new(b));
        }
        if a.cash().is_base() {
            return self.lane.quote_snapshot(a, side).await;
        }
        self.lane.way.fire("second", self.lane.shop.0.id);
        let gate = self.gate.lock().unwrap().take();
        if let Some((came, go)) = gate {
            let _ = came.send(());
            let _ = go.await;
        }
        let mut b = self.second.frozen(a.asset(), side);
        b.book.cash = a.cash().clone();
        Ok(Arc::new(b))
    }
    fn deeper(&self, seen: usize, rest: bool) -> arb::gateway::deep_book::Deeper {
        self.second.0.deep.deeper(seen, rest)
    }
    async fn quote_deep(&self, a: &Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        let (shop, sent) = (self.shop(a.cash()), Utc::now());
        let mut x = shop.full(a.asset(), side);
        x.book.cash = a.cash().clone();
        x.book.bids.truncate(rows as usize);
        shop.0.deep.asked.lock().unwrap().push(rows);
        Ok(arb::gateway::deep_book::snapshot(x, sent, rows, rows))
    }
    async fn quote_rest(&self, a: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.quote_snapshot(a, side).await
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        if req.cash.is_base() {
            return self.lane.trade(req).await;
        }
        let r = self.second.order(req, false)?;
        // Монеты у биржи одни на обе пары.
        *self.lane.shop.0.coin.lock().unwrap() -= r.filled_qty;
        Ok(r)
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.trade(req).await
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.lane.balances().await
    }
    fn withdraw_closed(&self) -> Option<WithdrawClosed> {
        let left = self.shut.lock().unwrap().as_ref()?.saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some(WithdrawClosed { left, gap: Duration::from_millis(100) })
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        self.lane.withdraw(req).await
    }
    async fn withdrawal_status(&self, id: &str) -> GatewayResult<Transfer> {
        self.lane.withdrawal_status(id).await
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        self.lane.check_connection().await
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        self.lane.coin_networks().await
    }
    async fn subscribe_market(&self, a: Vec<Pair>, loaded: Vec<String>, tx: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        self.lane.subscribe_market(a, loaded, tx).await
    }
    async fn deposit_address(&self, a: &Asset, net: &str) -> GatewayResult<String> {
        self.lane.deposit_address(a, net).await
    }
    async fn deposit_status(&self, a: &Asset, hash: &str) -> GatewayResult<Transfer> {
        self.lane.deposit_status(a, hash).await
    }
    async fn settlement_profile(&self, _: Address) -> GatewayResult<(u64, u8, Option<Decimal>)> {
        Ok((1, 18, None))
    }
    async fn withdraw_cost(&self, a: &Asset, net: &str, qty: Decimal) -> GatewayResult<Vec<Cost>> {
        *self.asked.lock().unwrap() += 1;
        if let Some((_, cur, amount)) = self.toll.lock().unwrap().filter(|x| x.0 == a.ticker) {
            return Ok(vec![Cost::new(CostKind::TransferGas, amount, cur, false)]);
        }
        self.lane.withdraw_cost(a, net, qty).await
    }
    async fn recheck_coins(&self, a: Vec<Asset>) -> GatewayResult<()> {
        self.lane.recheck_coins(a).await
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        self.lane.dex_families().await
    }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        self.lane.send_channels().await
    }
    async fn check_send_channel(&self, x: &str) -> GatewayResult<ConnectionCheck> {
        self.lane.check_send_channel(x).await
    }
}

pub struct Trip {
    pub r: Range,
    kind: Kind,
    pub here: Mix,
    pub there: Mix,
    pub dex: Mix,
}

/// Вторая пара площадки: её стакан, комиссия — в USDC.
fn second(like: &Shop, bids: Bids) -> Shop {
    Shop(Arc::new(State {
        id: like.0.id,
        kind: like.0.kind,
        bids: Mutex::new(bids),
        after_order: Default::default(),
        after_quote: Default::default(),
        replies: Default::default(),
        orders: Default::default(),
        quotes: Default::default(),
        cur: Mutex::new("USDC"),
        coin: Default::default(),
        coin_after: Default::default(),
        withdrawals: Default::default(),
        deep: Default::default(),
    }))
}

pub fn bids(rows: &[(&str, &str)]) -> Bids {
    rows.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect()
}

/// Чем стенд отличается от обычного: сеть в USDT, основные валюты бирж — USDT, бирж две.
#[derive(Clone, Copy, Default)]
pub struct Kind {
    /// Сеть сделки считает в USDC: у DEX это и валюта сети, и основная.
    pub net_usdc: bool,
    /// Основная валюта poloniex — тоже USDC, и её основной стакан — стакан USDC.
    pub there_usdc: bool,
    /// Есть ещё одна третья биржа, mexc, с основной валютой USDC: список валют, монета и сети есть, цен нет.
    pub fourth: bool,
}

/// Стенд: стаканы к USDT и к USDC здесь и на третьей бирже. K человека — 0,5 у обеих; `there_k` пусто — у третьей его нет.
pub async fn trip(name: &str, here: (Bids, Bids), there: (Bids, Bids), there_k: &str) -> Trip {
    trip_of(name, here, there, there_k, Kind::default()).await
}

pub async fn trip_of(name: &str, here: (Bids, Bids), there: (Bids, Bids), there_k: &str, kind: Kind) -> Trip {
    let r = range(&format!("770m-{name}"), "1", "poloniex", 1).await;
    r.way.cuts.lock().unwrap().clear();
    *r.s.bingx.0.bids.lock().unwrap() = here.0;
    *r.s.polo.0.bids.lock().unwrap() = there.0;
    *r.s.bingx.0.coin.lock().unwrap() = d(QTY);
    let mix = |shop: &Shop, more| Mix { lane: Lane { shop: shop.clone(), way: r.way.clone() }, second: second(shop, more), asked: Default::default(), gate: Default::default(), swap: Default::default(), toll: Default::default(), shut: Default::default() };
    let (here, there, dex) = (mix(&r.s.bingx, here.1), mix(&r.s.polo, there.1), mix(&r.s.dex, vec![]));
    for x in [&here, &there, &dex] {
        r.s.core.inner.deps.gw.register(Arc::new(x.clone())).await;
    }
    // Основная валюта меняется только до списка: дальше она записана навсегда.
    let cur = |usdc: bool| json!(if usdc { "USDC" } else { "USDT" });
    r.s.set("dex.net_currency", Some("bsc_dex"), cur(kind.net_usdc)).await;
    for (x, usdc) in [("bsc_dex", kind.net_usdc), ("poloniex", kind.there_usdc), ("mexc", true)].into_iter().take(if kind.fourth { 3 } else { 2 }) {
        r.s.set("venue.quote_asset", Some(x), cur(usdc)).await;
    }
    if kind.net_usdc {
        *r.s.dex.0.cur.lock().unwrap() = "USDC";
    }
    if kind.there_usdc {
        *r.s.polo.0.cur.lock().unwrap() = "USDC";
        *r.s.polo.0.bids.lock().unwrap() = there.second.0.bids.lock().unwrap().clone();
    }
    let exchanges = ["bingx", "poloniex", "mexc"].into_iter().take(if kind.fourth { 3 } else { 2 });
    if kind.fourth {
        r.s.core.inner.kinds.write().unwrap().push((v("mexc"), VenueKind::Cex));
        r.s.set("venue.networks_stale_s", Some("mexc"), json!(3600)).await;
        r.s.set("venue.enabled", Some("mexc"), json!(true)).await;
    }
    for x in exchanges {
        r.s.set("venue.bsc_network", Some(x), json!("BEP20")).await;
        r.s.set("venue.quote_list", Some(x), json!(["USDT", "USDC"])).await;
        r.s.set("venue.quote_k_manual", Some(x), json!(true)).await;
    }
    // Запас на движение цены — ноль: «перегнать или остаться» решают цены, а не он.
    r.s.set("profit.price_move_k", None, json!("0")).await;
    for x in ["bingx", "bsc_dex"] {
        for (name, val) in [("profit.transit_mode", json!("manual")), ("profit.transit_manual_s", json!(16)), ("venue.status_poll_ms", json!(10)), ("transfer.max_time_s", json!(60))] {
            r.s.set(name, Some(x), val).await;
        }
    }
    cash_rate_job::start(&r.s.core).await;
    let t = Trip { r, kind, here, there, dex };
    t.k("bingx", "0.5").await;
    if !there_k.is_empty() {
        t.k("poloniex", there_k).await;
    }
    if kind.fourth {
        t.k("mexc", "0.5").await;
    }
    t.calm().await;
    for (from, to) in [("bingx", "bsc_dex"), ("bingx", "poloniex"), ("poloniex", "bingx"), ("bsc_dex", "poloniex"), ("bsc_dex", "bingx")] {
        for cash in [BASE, usdc()] {
            for i in 0..60 {
                // Ряды пар — разные: у пары к USDC цена ходит вдвое сильнее.
                let up = if cash.is_base() { "0.0078234" } else { "0.0078468" };
                let (p, at) = (d(if i % 2 == 0 { "0.0078" } else { up }), Utc::now() - chrono::Duration::seconds(600 - i * 10));
                t.core().inner.vol.lock().unwrap().sample(&v(to), &asset(), &cash, Side::Sell, &v(from), p, at, Some(60));
            }
        }
    }
    t
}

impl Trip {
    pub fn core(&self) -> &arb::core::Core {
        &self.r.s.core
    }

    /// K человека у биржи: USDC к USDT.
    pub async fn k(&self, at: &str, k: &str) {
        self.r.s.set("venue.quote_k", Some(at), json!([format!("USDC {k}")])).await;
        for _ in 0..500 {
            if self.core().inner.cash_rates.all().get(&v(at)).and_then(|m| m.get("USDC")).is_some_and(|r| r.k == d(k)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("K {k} у {at} не появился");
    }

    /// После смены настроек: пересборка стёрла монету стенда — ставим снова.
    pub async fn calm(&self) {
        self.r.settled().await;
        self.coins();
        self.rules("1");
        // Адрес валюты сети у стенда — адрес монеты (units_known): здесь у денег адреса свои, а единицы монеты подтверждает чтение контракта.
        let own = if self.kind.net_usdc { "USDC" } else { "USDT" };
        *self.core().inner.usdt.write().unwrap() = Ok(contract(own));
        *self.core().inner.cash_addr.write().unwrap() = ["USDT", "USDC"].into_iter().filter(|t| *t != own).map(|t| ((None, t.to_string()), contract(t))).collect();
        let dir = Direction { asset: asset(), buy_on: v("bingx"), sell_on: v("poloniex"), buy_cash: BASE, sell_cash: BASE };
        for _ in 0..500 {
            let _ = arb::core::settlement_unit::ratio(self.core(), &dir);
            let got = arb::core::relay_value::value_parts(self.core(), &dir.buy_on, &dir.sell_on, &asset(), d(QTY), None).await;
            if !got.is_err_and(|e| e.contains("единиц")) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("единицы монеты не подтверждены");
    }

    /// Вторая пара монеты открыта на обеих биржах; монета есть и на DEX.
    pub fn coins(&self) {
        self.r.s.coins(true, &["bingx", "poloniex", "bsc_dex"]);
        let mut coins = self.core().inner.coins.write().unwrap();
        let mut rows = coins.live.as_ref().clone();
        for p in rows.iter_mut().flat_map(|c| c.presence.iter_mut()).filter(|p| p.info.is_some()) {
            p.more = vec![PairSide { cash: usdc(), can_buy: true, can_sell: true, excluded: vec![] }];
            // Основная валюта — уже USDC: вторая пара была бы той же самой.
            if self.kind.there_usdc && p.venue == v("poloniex") {
                p.more.clear();
            }
        }
        for c in rows.iter_mut().filter(|_| self.kind.fourth) {
            let mut p = c.presence.iter().find(|p| p.venue == v("poloniex")).unwrap().clone();
            p.venue = v("mexc");
            p.info.as_mut().unwrap().venue = v("mexc");
            c.presence.push(p);
        }
        coins.live = Arc::new(rows);
        drop(coins);
        if self.kind.fourth {
            let mut nets = self.core().inner.networks.write().unwrap();
            let rows = nets.get(&v("poloniex")).unwrap().iter().cloned().map(|i| CoinNetworkInfo { venue: v("mexc"), ..i }).collect();
            nets.insert(v("mexc"), Arc::new(rows));
        }
    }

    /// Правила обеих пар на обеих биржах; минимум суммы пары к USDC — `min`.
    pub fn rules(&self, min: &str) {
        for x in ["bingx", "poloniex"] {
            self.pairs(x, min, None);
        }
    }

    /// Все пары биржи — одним ответом: новый справочник пар заменяет прежний.
    fn pairs(&self, at: &str, min: &str, swap: Option<arb::gateway::events::SpotPairState>) {
        let mut more = pair(None);
        (more.cash, more.min_notional) = (usdc(), Some(d(min)));
        let tickers = [COIN, "USDC"].iter().take(1 + usize::from(swap.is_some())).map(|t| t.to_string()).collect();
        let pairs = [pair(None), more].into_iter().chain(swap).collect();
        let ev = MarketEvent::SpotPairs { venue: v(at), tickers, pairs, loaded_at: Utc::now(), cut: vec![] };
        self.core().inner.market.write().unwrap().apply(ev);
    }

    /// Ордера пары на третьей бирже: количество и цена заявки.
    pub fn sold(&self, c: &Cash) -> Vec<(Decimal, Decimal)> {
        orders(self.there.shop(c))
    }

    /// То же здесь.
    pub fn sold_here(&self, c: &Cash) -> Vec<(Decimal, Decimal)> {
        orders(self.here.shop(c))
    }

    /// Сколько раз спросили цену перевода с кошелька DEX.
    pub fn asked(&self) -> usize {
        std::mem::take(&mut *self.dex.asked.lock().unwrap())
    }

    /// Следующий вопрос о стакане USDC на третьей бирже замрёт: первый конец — он пришёл, второй — отпустить.
    pub fn hold(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let ((came, seen), (go, wait)) = (oneshot::channel(), oneshot::channel());
        *self.there.gate.lock().unwrap() = Some((came, wait));
        (seen, go)
    }

    /// На бирже меняют USDT на USDC по `ask`: правила и кадр пары обмена — в памяти рынка. Шаг 0,001 USDC, комиссия — 0,1 % в USDT.
    pub fn swap(&self, at: &str, ask: &str) {
        let mix = if at == "bingx" { &self.here } else { &self.there };
        *mix.swap.lock().unwrap() = Some(d(ask));
        let asset = Asset { chain: None, ticker: "USDC".into(), contract: None };
        let rules = arb::gateway::events::SpotPairState { ticker: "USDC".into(), step_size: d("0.001"), ..pair(None) };
        let side = |p: &str| bids(&[(p, "1000000")]);
        let book = OrderBook { venue: v(at), asset, bids: side("0.4"), asks: side(ask), exchange_time: None, received_at: Utc::now(), cash: BASE };
        self.pairs(at, "1", Some(rules));
        self.core().inner.market.write().unwrap().apply(MarketEvent::Book(book));
    }

    /// USDT и USDC у бирж выводятся на сеть сделки, комиссия — 1; адреса — свои (calm).
    pub fn cash_nets(&self) {
        let mut all = self.core().inner.networks.write().unwrap();
        for rows in all.values_mut() {
            for t in ["USDT", "USDC"] {
                let t = Asset { chain: None, ticker: t.into(), contract: Some(contract(t)) };
                let mut row = rows[0].clone();
                (row.asset, row.withdraw_fee, row.withdraw_min) = (t, Some(Decimal::ONE), Some(Decimal::ONE));
                Arc::make_mut(rows).push(row);
            }
        }
    }
}

impl Trip {
    /// Вывод с bingx закрыт биржей на столько.
    pub fn shut(&self, long: Duration) {
        *self.here.shut.lock().unwrap() = Some(Instant::now() + long);
    }
}

fn orders(s: &Shop) -> Vec<(Decimal, Decimal)> {
    s.0.orders.lock().unwrap().iter().map(|(r, _)| (r.qty, r.worst_price.get())).collect()
}

/// Снимок валют сделки: покупка на DEX, продажа по плану на бирже `sell_on` за `sell`, учёт в `unit`, K входа `k` у площадок плана.
pub fn listed(mut x: Deal, (sell_on, sell): (&str, Cash), unit: &str, k: &str) -> Deal {
    let at = Utc::now();
    x.cash = Some(Box::new(DealCash {
        unit: unit.into(),
        buy: unit.into(),
        k: [sell_on, "bsc_dex"].map(|x| Rate { venue: v(x), cur: "USDC".into(), k: d(k), manual: true, at }).to_vec(),
        main: vec![(v(sell_on), "USDT".into()), (v("bsc_dex"), unit.into())],
        sell: if sell.is_base() { "USDT".into() } else { "USDC".into() },
        dex_out: None,
        back: None,
        goes: Some(Goes::Off),
        unpriced: Decimal::ZERO,
        closing: None,
        steps: vec![],
        ways: vec![],
        moved: None,
        priors: vec![], swapped: vec![],
    }));
    (x.direction.sell_on, x.direction.sell_cash) = (v(sell_on), sell);
    x
}
