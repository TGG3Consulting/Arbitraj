//! Файл: tests/multicur_cases_common/mod.rs
//! Что делает: решение 770 — стенд случаев Д1–Д13 (проект, 5.3): ядро с биржами bingx и mexc и площадкой DEX одной сети; цены, комиссии,
//! сети валют и K — числа случая. Всё СОСТАВЛЕНО по таблице проекта: монета 1000 штук, комиссия пары 0,1 %, пары обмена 0,05 %, вывод
//! монеты 2, вывод валюты 0,30, приход 998. Расчёт, контекст, маршрут и план считает ядро.
//! Кто вызывает: tests/multicur_cases_770.rs, multicur_route_770.rs, multicur_refusals_single_770.rs. От чего зависит: arb::core, tests/{t533,t198}_common.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy_primitives::Address;
use arb::core::Core;
use arb::core::cash_rate_job;
use arb::core::costs::{self, Calc};
use arb::core::dirctx::DirCtx;
use arb::core::registry::{CoinEntry, PairSide, Presence};
use arb::core::signal::{Prices, SpreadView, State};
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::gateway::frozen::{BookFee, FrozenBook, QuoteSnapshot};
use arb::gateway::rate_bound::{DexBound, RateBound};
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::t533_common::{USDC_BASE, USDT_BSC, core, set, v};

pub const X: &str = "XCOIN";
const DEEP: i64 = 1_000_000_000;

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Тело теста в потоке с большим стеком: расчёт в отладочной сборке в обычный не помещается.
pub fn big<F: Future<Output = ()> + Send + 'static>(body: F) {
    let run = move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(60), body).await }).expect("тест не закончился");
    };
    std::thread::Builder::new().stack_size(32 << 20).spawn(run).unwrap().join().unwrap();
}

/// Сеть бота: площадка DEX, валюта сети, газ обмена и перевода в ней.
#[derive(Clone, Copy)]
pub struct Net {
    pub dex: &'static str,
    pub chain: Option<&'static str>,
    pub d: &'static str,
    gas: (&'static str, &'static str),
}

pub const BSC: Net = Net { dex: "bsc_dex", chain: None, d: "USDT", gas: ("0.05", "0.02") };
pub const BASE: Net = Net { dex: "base_dex", chain: Some("base"), d: "USDC", gas: ("0.01", "0.01") };

/// Адрес монеты и валют стенда.
fn contract(cur: &str) -> Address {
    let own = |n: u8| Address::from([n; 20]);
    match cur {
        "USDT" => USDT_BSC,
        "USDC" => USDC_BASE,
        "FDUSD" => own(0xfd),
        _ => own(0x77),
    }
}

/// Пара площадки: площадка, монета, валюта пары.
type Row = (String, String, String);

/// Цены площадок (покупатель, продавец); сколько монеты продаёт площадка.
#[derive(Default)]
struct Shelf {
    pairs: Mutex<HashMap<Row, (Decimal, Decimal)>>,
    depth: Mutex<Option<Decimal>>,
}

struct Shop {
    id: &'static str,
    dex: bool,
    main: &'static str,
    gas: (Decimal, Decimal),
    shelf: Arc<Shelf>,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

#[async_trait::async_trait]
#[rustfmt::skip]
impl Venue for Shop {
    fn id(&self) -> VenueId { v(self.id) }
    fn kind(&self) -> VenueKind { if self.dex { VenueKind::Dex } else { VenueKind::Cex } }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(Shop { id: self.id, dex: self.dex, main: self.main, gas: self.gas, shelf: self.shelf.clone() }))
    }
    async fn quote(&self, on: &Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        let cur = match on.cash() { Cash::Named(t) => t.to_string(), _ => self.main.to_string() };
        let key = (self.id.to_string(), on.ticker.clone(), cur.clone());
        let Some((bid, ask)) = self.shelf.pairs.lock().unwrap().get(&key).copied() else {
            return Err(GatewayError::new(ErrorCode::NoRoute, Some(self.id()), format!("стенд: пары {key:?} нет")));
        };
        let price = if side == Side::Buy { ask } else { bid };
        let fee = if on.ticker == X { d("0.001") } else { d("0.0005") };
        let cost = if self.dex { Cost::new(CostKind::Gas, self.gas.0, cur, false) } else { Cost::new(CostKind::TradeFee, qty * price * fee, cur, false) };
        let depth = self.shelf.depth.lock().unwrap().filter(|_| on.ticker == X && side == Side::Buy).unwrap_or(Decimal::from(DEEP));
        Ok(Quote {
            venue: self.id(), asset: on.asset().clone(), side, qty, fillable_qty: qty.min(depth), avg_price: price, costs: vec![cost],
            route: None, signal_route: None, pick: None, at: chrono::Utc::now(), cash: on.cash().clone(), raw: None,
        })
    }
    /// Снимок стакана биржи — для отсева; у DEX снимка нет.
    async fn quote_snapshot(&self, on: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        let q = self.quote(on, side, Decimal::ONE).await?;
        if self.dex { return unused(); }
        let level = vec![PriceLevel { price: q.avg_price, qty: Decimal::from(5000) }];
        let now = chrono::Utc::now();
        let book = OrderBook { venue: self.id(), asset: on.asset().clone(), bids: level.clone(), asks: level, exchange_time: None, received_at: now, cash: on.cash().clone() };
        let fee = BookFee { rate: d("0.001"), per_coin: false, asset: q.costs[0].asset.clone(), paid_in: None };
        Ok(Arc::new(FrozenBook { venue: self.id(), asset: on.asset().clone(), side, book, fee, taken_at: now }))
    }
    /// Верх курса обмена DEX: цена стенда одна на любой объём.
    fn rate_bound(&self, on: &Pair, side: Side) -> RateBound {
        let key = (self.id.to_string(), on.ticker.clone(), self.main.to_string());
        let Some((bid, ask)) = self.shelf.pairs.lock().unwrap().get(&key).copied().filter(|_| self.dex) else {
            return RateBound::na("venue", "биржа");
        };
        RateBound::Bound(DexBound { rho: if side == Side::Buy { Decimal::ONE / ask } else { bid }, pools: 1, hops: 1, ..Default::default() })
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        Ok(vec![Cost::new(CostKind::TransferGas, self.gas.1, self.main.to_string(), false)])
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        let row = |t: &str| Balance { venue: self.id(), asset: t.into(), free: Decimal::from(DEEP), locked: Decimal::ZERO };
        Ok(["USDT", "USDC", "FDUSD"].map(row).to_vec())
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> { unused() }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> { unused() }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<Pair>, _: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> { unused() }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}

/// Стенд случая.
pub struct Desk {
    pub core: Core,
    pub net: Net,
    main: &'static str,
    shelf: Arc<Shelf>,
}

/// Подпись валюты у биржи с основной `main`.
pub fn cash(main: &str, cur: &str) -> Cash {
    if main == cur { Cash::Base } else { Cash::Named(cur.into()) }
}

/// Настройки толкают фоновую пересборку справочника, а та стирает монету и сети стенда. Толчки после одной последней пересборки
/// забирают ждущие задачи теста: очередь толчков — по порядку ожидания.
async fn quiet(core: &Core) {
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    for _ in 0..1000 {
        let c = core.clone();
        tokio::spawn(async move { c.inner.kick_rebuild.notified().await });
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    core.request_rebuild();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
}

impl Desk {
    /// Бот сети `net`, основная валюта бирж `main`; `list` — список валют обеих бирж (пусто — списка нет). K(USDC) = 0,9990, K(FDUSD) = 0,9980.
    pub async fn new(name: &str, net: Net, main: &'static str, list: &[&str]) -> Desk {
        let mut nets = vec![("venue.bsc_network", ["BEP20", "BSC"])];
        if net.chain.is_some() {
            nets.push(("venue.base_network", ["BASE", "BASE"]));
        }
        let mut dexes = vec![(net.dex, net.chain.unwrap_or("bsc"), net.d)];
        if net.chain.is_some() {
            dexes.push(("bsc_dex", "bsc", "USDT"));
        }
        let core = core(&format!("770-cases-{name}"), false, main, &nets, &dexes).await;
        set(&core, "dex.default_chain", Scope::Global, json!("bsc")).await;
        if net.chain.is_some() {
            // Бот Base на старой базе: сеть по умолчанию — BSC, её площадка выключена.
            set(&core, "venue.enabled", Scope::Venue("bsc_dex".into()), json!(false)).await;
        }
        let desk = Desk { core, net, main, shelf: Default::default() };
        desk.tuned().await;
        for id in ["bingx", "mexc", net.dex] {
            let dex = id == net.dex;
            let shop = Shop { id, dex, main: if dex { net.d } else { main }, gas: (d(net.gas.0), d(net.gas.1)), shelf: desk.shelf.clone() };
            desk.core.inner.deps.gw.register(Arc::new(shop)).await;
        }
        for id in ["bingx", "mexc"].into_iter().filter(|_| !list.is_empty()) {
            let at = || Scope::Venue(id.into());
            set(&desk.core, "venue.quote_list", at(), json!(list)).await;
            set(&desk.core, "venue.quote_k_manual", at(), json!(true)).await;
            let k: Vec<&str> = [("USDC", "USDC 0.9990"), ("FDUSD", "FDUSD 0.9980")].into_iter().filter(|(c, _)| list.contains(c)).map(|(_, k)| k).collect();
            set(&desk.core, "venue.quote_k", at(), json!(k)).await;
        }
        if !list.is_empty() {
            cash_rate_job::start(&desk.core).await;
            for _ in 0..500 {
                if desk.core.inner.cash_rates.all().len() == 2 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
        quiet(&desk.core).await;
        desk.nets(&["USDT", "USDC", "FDUSD"]);
        desk
    }

    /// Настройки расчёта: возврат в каждой сделке, запаса на движение цены нет, минимумов прибыли почти нет.
    async fn tuned(&self) {
        let all: &[(&str, Value)] = &[
            ("usdt_return.mode", json!("per_trade")), ("profit.sigma_window_min", json!(60)), ("profit.price_move_k", json!("0")),
            ("cex_cex.untaxed_ok", json!(true)), ("money.min_profit_usd", json!("0.1")), ("money.min_profit_pct", json!("0.1")),
            ("money.max_per_trade_usd", json!("5000")), ("money.max_per_coin_usd", json!("50000")), ("money.max_in_transit_usd", json!("50000")),
            ("risk.max_daily_loss_usd", json!("1000")), ("size.bisect_steps", json!(20)), ("size.grid_points", json!(4)), ("size.refine_steps", json!(4)),
            ("size.max_evals", json!(200)), ("size.tolerance_pct", json!("0.1")), ("log.step_timing", json!(false)),
        ];
        for (name, x) in all {
            set(&self.core, name, Scope::Global, x.clone()).await;
        }
        for id in ["bingx", "mexc", self.net.dex] {
            let own: &[(&str, Value)] = &[
                ("profit.transit_mode", json!("manual")), ("profit.transit_manual_s", json!(40)), ("profit.liquidity_share_h", json!("1")),
                ("venue.networks_stale_s", json!(3600)), ("venue.book_stale_ms", json!(600_000)),
            ];
            for (name, x) in own {
                set(&self.core, name, Scope::Venue(id.into()), x.clone()).await;
            }
        }
        for (name, x) in [("exec.dex_slippage_pct", json!("0.5")), ("dex.gas_ticker", json!("GAS")), ("venue.quote_asset", json!(self.net.d))] {
            set(&self.core, name, Scope::Venue(self.net.dex.into()), x).await;
        }
        let a = self.core.inner.deps.settings.accounts();
        let id = a.reserve_id().await.unwrap();
        a.add(&id, "стенд", &format!("wallet.{id}.key"), &format!("wallet:{id}"), "тест").await.unwrap();
        for row in ["bingx", "mexc"] {
            a.map_set(row, Some(&id), "тест").await.unwrap();
        }
    }

    pub fn chain(&self) -> Option<ChainId> {
        self.net.chain.map(|c| ChainId(c.into()))
    }

    pub fn asset(&self, ticker: &str) -> Asset {
        Asset { chain: self.chain(), ticker: ticker.into(), contract: Some(contract(ticker)) }
    }

    /// Сети бирж: монета и валюты `cash` сети бота; адреса валют — в памяти ядра.
    pub fn nets(&self, cash: &[&str]) {
        let names = if self.net.chain.is_some() { ["BASE", "BASE"] } else { ["BEP20", "BSC"] };
        for (id, net) in ["bingx", "mexc"].into_iter().zip(names) {
            let row = |t: &str| CoinNetworkInfo {
                venue: v(id),
                asset: self.asset(t),
                network: net.into(),
                deposit_enabled: true,
                withdraw_enabled: true,
                withdraw_fee: Some(if t == X { d("2") } else { d("0.30") }),
                use_net_withdrawal_budget: false,
                withdraw_fee_pct: None,
                withdraw_min: Some(d("5")),
                withdraw_max: None,
                deposit_min: Some(d("1")),
                deposit_confirmations: None,
                withdraw_precision: None,
                withdraw_step: None,
                updated_at: chrono::Utc::now(),
            };
            let rows = std::iter::once(X).chain(cash.iter().copied()).map(row).collect();
            self.core.inner.networks.write().unwrap().insert(v(id), Arc::new(rows));
        }
        match self.chain() {
            None => *self.core.inner.usdt.write().unwrap() = Ok(contract(self.net.d)),
            Some(c) => drop(self.core.inner.usdt_other.write().unwrap().insert(c, contract(self.net.d))),
        }
        let other = cash.iter().filter(|c| **c != self.net.d).map(|c| ((self.chain(), c.to_string()), contract(c)));
        *self.core.inner.cash_addr.write().unwrap() = other.collect();
    }

    /// Правит запись валюты у биржи.
    pub fn edit(&self, id: &str, cur: &str, f: impl Fn(&mut CoinNetworkInfo)) {
        let mut nets = self.core.inner.networks.write().unwrap();
        let mut rows = nets[&v(id)].to_vec();
        f(rows.iter_mut().find(|i| i.asset.ticker == cur).expect("валюта есть у биржи"));
        nets.insert(v(id), Arc::new(rows));
    }

    /// Сколько монеты продаёт площадка покупки: подбор объёма берёт ровно столько.
    pub fn depth(&self, qty: &str) {
        *self.shelf.depth.lock().unwrap() = Some(d(qty));
    }

    /// Цена площадки: `price` — и покупателя, и продавца. У биржи — ещё стакан и правила пары в памяти рынка.
    pub fn price(&self, id: &str, base: &str, cur: &str, price: &str) {
        let key = (id.to_string(), base.to_string(), cur.to_string());
        self.shelf.pairs.lock().unwrap().insert(key, (d(price), d(price)));
        if id != self.net.dex {
            self.market(id);
        }
    }

    /// Правила пары биржи — в память рынка вместе со стаканами всех её пар.
    pub fn market(&self, id: &str) {
        self.market_with(id, |_| {});
    }

    pub fn market_with(&self, id: &str, f: impl Fn(&mut SpotPairState)) {
        let all = self.shelf.pairs.lock().unwrap().clone();
        let own: Vec<_> = all.into_iter().filter(|((at, ..), _)| at == id).collect();
        let mut m = self.core.inner.market.write().unwrap();
        let mut rules = vec![];
        for ((_, base, cur), (bid, ask)) in own {
            let deep = |price, qty| vec![PriceLevel { price, qty }];
            let depth = self.shelf.depth.lock().unwrap().filter(|_| base == X).unwrap_or(Decimal::from(DEEP));
            m.apply(MarketEvent::Book(OrderBook {
                venue: v(id),
                asset: Asset { chain: None, ticker: base.clone(), contract: None },
                bids: deep(bid, Decimal::from(DEEP)),
                asks: deep(ask, depth),
                exchange_time: None,
                received_at: chrono::Utc::now(),
                cash: cash(self.main, &cur),
            }));
            let mut p = SpotPairState {
                ticker: base.clone(),
                status: 1,
                online: true,
                api_buy: true,
                api_sell: true,
                step_size: if base == X { Decimal::ONE } else { d("0.01") },
                min_notional: Some(d("5")),
                max_notional: None,
                min_qty: None,
                max_qty: None,
                order_block: None,
                price_band: None,
                cash: cash(self.main, &cur),
            };
            f(&mut p);
            rules.push(p);
        }
        let tickers = rules.iter().filter(|p| p.cash.is_base()).map(|p| p.ticker.clone()).collect();
        m.apply(MarketEvent::SpotPairs { venue: v(id), tickers, pairs: rules, loaded_at: chrono::Utc::now(), cut: vec![] });
    }

    /// Стакан пары к основной валюте в памяти рынка хуже котировки: покупатели — по `bid`. Это худшая цена плана.
    pub fn worst(&self, id: &str, bid: &str) {
        let level = |price: &str| vec![PriceLevel { price: d(price), qty: Decimal::from(DEEP) }];
        let asset = Asset { chain: None, ticker: X.into(), contract: None };
        let book = OrderBook { venue: v(id), asset, bids: level(bid), asks: level("2"), exchange_time: None, received_at: chrono::Utc::now(), cash: Cash::Base };
        self.core.inner.market.write().unwrap().apply(MarketEvent::Book(book));
    }

    /// Направление и валюты его пар; монета — в справочнике, налог 0, σ измерена. DEX — "".
    pub fn way(&self, buy: (&str, &str), sell: (&str, &str)) -> Direction {
        let side = |(id, cur): (&str, &str)| (v(id), if id == self.net.dex { Cash::Base } else { cash(self.main, cur) });
        let ((buy_on, buy_cash), (sell_on, sell_cash)) = (side(buy), side(sell));
        let way = Direction { asset: self.asset(X), buy_on, sell_on, buy_cash, sell_cash };
        let presence = ["bingx", "mexc", self.net.dex].map(|id| {
            let nets = self.core.inner.networks.read().unwrap();
            let info = nets.get(&v(id)).and_then(|all| all.iter().find(|i| i.asset.ticker == X).cloned());
            let more = ["USDT", "USDC", "FDUSD"].into_iter().filter(|c| info.is_some() && *c != self.main);
            Presence {
                venue: v(id),
                ticker: X.into(),
                network: info.as_ref().map(|i| i.network.clone()),
                can_receive: true,
                can_send: true,
                can_buy: true,
                can_sell: true,
                excluded: vec![],
                info: info.clone(),
                via: None,
                more: more.map(|c| PairSide { cash: Cash::Named(c.into()), can_buy: true, can_sell: true, excluded: vec![] }).collect(),
                base_off: vec![],
            }
        });
        let coin = CoinEntry {
            asset: way.asset.clone(),
            presence: presence.to_vec(),
            block: None,
            problem: None,
            wait: None,
            cex_cex: None,
            cex_cex_off: vec![],
            cex_cex_deny: vec![],
        };
        self.core.inner.coins.write().unwrap().live = Arc::new(vec![coin]);
        let zero = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
        let now = chrono::Utc::now();
        let check = CoinCheck { venue: v(self.net.dex), asset: way.asset.clone(), taxes: CheckState::Known(zero), source: "стенд".into(), checked_at: Some(now), wait: None };
        self.core.inner.market.write().unwrap().apply(MarketEvent::CoinCheck(check));
        self.seen(&way, buy);
        let mut vol = self.core.inner.vol.lock().unwrap();
        for (s, p) in [(20, 1000), (10, 1001)] {
            vol.sample(&way.sell_on, &way.asset, &way.sell_cash, Side::Sell, &way.buy_on, Decimal::new(p, 3), now - chrono::Duration::seconds(s), Some(60));
        }
        way
    }

    /// Строка «Живого экрана» с ценой покупки: подбор объёма у площадки DEX берёт цену из неё.
    fn seen(&self, way: &Direction, (id, cur): (&str, &str)) {
        let cur = if id == self.net.dex { self.net.d } else { cur };
        let Some((_, ask)) = self.shelf.pairs.lock().unwrap().get(&(id.to_string(), X.to_string(), cur.to_string())).copied() else { return };
        let at = chrono::Utc::now();
        let prices = Prices { buy: ask, sell: ask, venue_sale: None, fees_pct: Decimal::ZERO, qty: Decimal::ONE, buy_at: at, sell_at: at, own: None };
        let view = SpreadView {
            direction: way.clone(),
            prices: Some(prices),
            spread_pct: None,
            state: State::Candidate,
            above_since: None,
            updates: 1,
            at,
            trigger: Default::default(),
            skipped_hold: false,
            cex_still_ms: None,
            ripen_at: None,
            pool_at: None,
            pool_block: None,
            eval_started: None,
        };
        self.core.inner.spreads.write().unwrap().insert(way.clone(), view);
    }

    pub fn cx(&self, way: &Direction) -> DirCtx {
        DirCtx::build(&self.core, way).unwrap_or_else(|e| panic!("{e}"))
    }

    pub fn refused(&self, way: &Direction) -> String {
        DirCtx::build(&self.core, way).err().expect("контекста быть не должно")
    }

    /// Промежуточные монеты площадки DEX: ими кошелёк меняет валюту возврата.
    pub async fn wallet(&self, all: &[&str]) {
        let at = || Scope::Venue(self.net.dex.into());
        set(&self.core, "dex.intermediate_tokens", at(), json!(all.iter().map(|c| contract(c).to_string()).collect::<Vec<_>>())).await;
        set(&self.core, "dex.intermediate_enabled", at(), json!(true)).await;
    }

    pub async fn plan(&self, way: &Direction, qty: &str) -> Calc {
        costs::evaluate(&self.core, &self.cx(way), d(qty)).await.unwrap_or_else(|e| panic!("{e}"))
    }
}

/// Сумма статей вида `kind` в валюте сети.
pub fn cost(plan: &Calc, kind: CostKind) -> Decimal {
    plan.costs.iter().filter(|l| l.kind == kind).filter_map(|l| l.usdt).sum()
}
