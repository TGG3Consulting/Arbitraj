//! Файл: tests/multicur_cases_common/mod.rs
//! Что делает: решение 770 — стенд случаев Д1–Д13 (проект, 5.3): ядро с биржами bingx и mexc и площадкой DEX одной сети; цены, комиссии,
//! сети валют и K — числа случая. Всё СОСТАВЛЕНО по таблице проекта: монета 1000 штук, комиссия пары 0,1 %, пары обмена 0,05 %, вывод
//! монеты 2, вывод валюты 0,30, приход 998. K у бирж РАЗНЫЕ, газ — монетой сети (её цена — на bingx), комиссия обмена — бывает третьей монетой.
//! Расчёт, контекст, маршрут и план считает ядро; ожидаемые числа — docs/notes/scripts/multicur_770_cases.py. Стенд записывает каждую котировку.
//! Кто вызывает: tests/multicur_cases_770.rs, multicur_route_770.rs, multicur_sale_770.rs, multicur_refusals_single_770.rs. От чего зависит: arb::core, tests/{t533,t198}_common.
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
use arb::gateway::frozen::{FrozenQuote, QuoteSnapshot};
use arb::gateway::rate_bound::{DexBound, RateBound};
use arb::gateway::tip_budget::{self, ProfitBudget};
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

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
    /// Монета газа, её цена в USDT, газ обмена и перевода в ней.
    gas: (&'static str, &'static str, &'static str, &'static str),
}

pub const BSC: Net = Net { dex: "bsc_dex", chain: None, d: "USDT", gas: ("BNB", "500", "0.0001", "0.00004") };
pub const BASE: Net = Net { dex: "base_dex", chain: Some("base"), d: "USDC", gas: ("ETH", "2500", "0.000004", "0.000004") };
/// K бирж к USDT: биржа, USDC, FDUSD.
const RATES: [(&str, &str, &str); 2] = [("bingx", "0.9990", "0.9980"), ("mexc", "0.9980", "0.9970")];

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

/// Чем биржа берёт комиссию пары обмена: не названо — валютой пары.
#[derive(Clone, Copy)]
pub enum Fee {
    /// Монетой скидки: ответ называет сумму в валюте пары и монету.
    Discount(&'static str),
    /// Третьей монетой: её количество; цена монеты в валюте пары.
    Coin(&'static str, &'static str),
}

/// Один вопрос о цене: площадка, монета, снимок ли (нет — живая котировка), окончательный ли расчёт.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub at: String,
    pub coin: String,
    /// Валюта цены.
    pub cur: String,
    pub snap: bool,
    pub last: bool,
    /// Спрошено «без узла»: площадке можно только память.
    pub quiet: bool,
}

/// Придержанный вопрос: валюта цены, сколько таких пропустить, «пришёл» и «отпустить».
type Hold = (&'static str, usize, oneshot::Sender<()>, oneshot::Receiver<()>);

/// Цены площадок (покупатель, продавец); сколько монеты продаёт площадка; комиссии, пределы и записи вопросов.
#[derive(Default)]
struct Shelf {
    pairs: Mutex<HashMap<Row, (Decimal, Decimal)>>,
    depth: Mutex<Option<Decimal>>,
    fees: Mutex<HashMap<&'static str, Fee>>,
    swap_gas: Mutex<Option<Decimal>>,
    /// Больше этого кошелёк не меняет: маршрута нет.
    wall: Mutex<Option<Decimal>>,
    /// Насколько цена обмена на кошельке ниже за каждую единицу объёма.
    slope: Mutex<Decimal>,
    /// То же у пар обмена бирж: продаём дешевле, покупаем дороже.
    bend: Mutex<Decimal>,
    /// На этот объём (до копеек) кошелёк обмен не считает.
    mute: Mutex<Option<Decimal>>,
    /// Больше этого кошелёк не обменяет: ответ — на сколько хватает.
    thin: Mutex<Option<Decimal>>,
    /// Сверх этого объёма каждая единица на кошельке дешевле на столько.
    cliff: Mutex<Option<(Decimal, Decimal)>>,
    /// Объёмы обмена на кошельке, о которых спросили.
    sized: Mutex<Vec<Decimal>>,
    /// После первого ответа окончательному расчёту цена этой пары станет такой.
    flip: Mutex<Option<(Row, Decimal)>>,
    /// Живая окончательная котировка этой пары — отказ.
    shut: Mutex<Option<Row>>,
    asked: Mutex<Vec<Asked>>,
    /// Предпроверка продажи на DEX: выход за монету, в валюте запроса; не задан — площадка её не умеет. И её запросы.
    presell: Mutex<Option<Decimal>>,
    presold: Mutex<Vec<TradeRequest>>,
    /// Ордера и бюджет чаевых, с которым каждый дошёл до площадки.
    orders: Mutex<Vec<(TradeRequest, Option<ProfitBudget>)>>,
    /// Сколько раз окончательный расчёт спросил газ перевода с кошелька.
    moves: Mutex<usize>,
    /// Минимум суммы ордера по своим правилам биржи; не задан — правил она не знает. И что ей показали: валюта пары и сумма в ней.
    least: Mutex<Option<Decimal>>,
    judged: Mutex<Vec<(String, Decimal)>>,
    /// Сколько раз у бирж спросили справочник сетей.
    nets_asked: Mutex<usize>,
    /// Следующая цена монеты за эту валюту: вопрос пришёл (первый конец) и ждёт разрешения (второй).
    hold: Mutex<Option<Hold>>,
}

#[derive(Clone)]
struct Shop {
    id: &'static str,
    dex: bool,
    main: &'static str,
    /// Монета газа и газ перевода.
    gas: (&'static str, Decimal),
    shelf: Arc<Shelf>,
}

/// Снимок стороны: цена и комиссии — те же, что у живой котировки, цена запомнена.
struct Shot {
    shop: Shop,
    on: Pair,
    side: Side,
    price: Decimal,
    book: Option<OrderBook>,
}

#[async_trait::async_trait]
impl FrozenQuote for Shot {
    async fn quote(&self, qty: Decimal) -> GatewayResult<Quote> {
        self.shop.answer(&self.on, self.side, qty, self.price)
    }
    fn book(&self) -> Option<&OrderBook> {
        self.book.as_ref()
    }
    fn taken_at(&self) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now()
    }
    fn describe(&self) -> String {
        format!("стенд {}", self.shop.id)
    }
}

impl Shop {
    fn row(&self, on: &Pair) -> Row {
        let cur = match on.cash() {
            Cash::Named(t) => t.to_string(),
            Cash::Token(x) => x.0.to_string(),
            _ => self.main.to_string(),
        };
        (self.id.to_string(), on.ticker.clone(), cur)
    }

    /// Придержанный вопрос о цене монеты ждёт разрешения теста.
    async fn held(&self, on: &Pair) {
        let cur = self.row(on).2;
        let mine = self.shelf.hold.lock().unwrap().take_if(|(at, skip, ..)| {
            if on.ticker != X || *at != cur {
                return false;
            }
            let now = *skip == 0;
            *skip = skip.saturating_sub(1);
            now
        });
        if let Some((_, _, came, go)) = mine {
            let _ = came.send(());
            let _ = go.await;
        }
    }

    /// Цена стороны; вопрос записан.
    fn price(&self, on: &Pair, side: Side, snap: bool) -> GatewayResult<Decimal> {
        let (row, last) = (self.row(on), arb::gateway::quote_stage::is_final());
        self.shelf.asked.lock().unwrap().push(Asked { at: self.id.into(), coin: on.ticker.clone(), cur: row.2.clone(), snap, last, quiet: arb::gateway::quote_stage::is_memory_only() });
        if last && !snap && self.shelf.shut.lock().unwrap().as_ref() == Some(&row) {
            return Err(GatewayError::new(ErrorCode::NoRoute, Some(self.id()), "стенд: окончательной котировки нет"));
        }
        let mut pairs = self.shelf.pairs.lock().unwrap();
        let Some((bid, ask)) = pairs.get(&row).copied() else {
            return Err(GatewayError::new(ErrorCode::NoRoute, Some(self.id()), format!("стенд: пары {row:?} нет")));
        };
        let mut flip = self.shelf.flip.lock().unwrap();
        if last && flip.as_ref().is_some_and(|(at, _)| *at == row) {
            let (at, new) = flip.take().unwrap();
            pairs.insert(at, (new, new));
        }
        Ok(if side == Side::Buy { ask } else { bid })
    }

    fn answer(&self, on: &Pair, side: Side, qty: Decimal, price: Decimal) -> GatewayResult<Quote> {
        let (coin, cur) = (on.ticker == X, self.row(on).2);
        if self.dex && !coin && self.shelf.wall.lock().unwrap().is_some_and(|max| qty > max) {
            return Err(GatewayError::new(ErrorCode::NoRoute, Some(self.id()), "стенд: пулов на такой объём нет"));
        }
        let price = if self.dex && !coin {
            self.shelf.sized.lock().unwrap().push(qty);
            if self.shelf.mute.lock().unwrap().is_some_and(|x| x == qty.round_dp(2)) {
                return Err(GatewayError::new(ErrorCode::NoRoute, Some(self.id()), "стенд: ответа нет"));
            }
            let done = self.shelf.thin.lock().unwrap().map_or(qty, |x| x.min(qty));
            let deep = self.shelf.cliff.lock().unwrap().map_or(Decimal::ZERO, |(from, step)| (done - from).max(Decimal::ZERO) * step / done);
            price - *self.shelf.slope.lock().unwrap() * done - deep
        } else if !self.dex && !coin {
            let bend = *self.shelf.bend.lock().unwrap() * qty;
            if side == Side::Buy { price + bend } else { price - bend }
        } else {
            price
        };
        let paid = qty * price;
        let cost = if self.dex {
            let gas = self.shelf.swap_gas.lock().unwrap().expect("газ задан");
            Cost::new(CostKind::Gas, gas, self.gas.0, false)
        } else {
            let own = |rate: &str| Cost::new(CostKind::TradeFee, paid * d(rate), cur.clone(), false);
            match self.shelf.fees.lock().unwrap().get(self.id).filter(|_| !coin) {
                _ if coin => own("0.001"),
                None => own("0.0005"),
                Some(Fee::Discount(t)) => own("0.0005").paid_with(t.to_string()),
                Some(Fee::Coin(t, price)) => Cost::new(CostKind::TradeFee, paid * d("0.0005") / d(price), *t, false),
            }
        };
        let thin = *self.shelf.thin.lock().unwrap();
        let depth = if self.dex && !coin { thin } else { self.shelf.depth.lock().unwrap().filter(|_| coin && side == Side::Buy) };
        let depth = depth.unwrap_or(Decimal::from(DEEP));
        Ok(Quote {
            venue: self.id(), asset: on.asset().clone(), side, qty, fillable_qty: qty.min(depth), avg_price: price, costs: vec![cost],
            route: None, signal_route: None, pick: None, at: chrono::Utc::now(), cash: on.cash().clone(), raw: None,
        })
    }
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
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, on: &Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.held(on).await;
        let price = self.price(on, side, false)?;
        self.answer(on, side, qty, price)
    }
    fn local_sell_rules(&self, order: &dyn Fn() -> Option<LocalSellOrder>) -> LocalSellRules {
        let Some(least) = *self.shelf.least.lock().unwrap() else { return LocalSellRules::Unknown };
        let o = order().expect("ордер по этому же стакану");
        let sum = o.qty * d(&o.worst.to_string());
        self.shelf.judged.lock().unwrap().push((self.row(&o.asset).2, sum));
        if sum < least { LocalSellRules::Rejected(format!("стенд: сумма {sum} меньше минимума {least}")) } else { LocalSellRules::Passed }
    }
    async fn quote_snapshot(&self, on: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.held(on).await;
        let price = self.price(on, side, true)?;
        let level = vec![PriceLevel { price, qty: Decimal::from(5000) }];
        let now = chrono::Utc::now();
        let book = OrderBook { venue: self.id(), asset: on.asset().clone(), bids: level.clone(), asks: level, exchange_time: None, received_at: now, cash: on.cash().clone() };
        Ok(Arc::new(Shot { shop: self.clone(), on: on.clone(), side, price, book: (!self.dex).then_some(book) }))
    }
    /// Верх курса обмена DEX: цена стенда одна на любой объём.
    fn rate_bound(&self, on: &Pair, side: Side) -> RateBound {
        if matches!(on.cash(), Cash::Token(_)) {
            return RateBound::na("cash", "за другую валюту");
        }
        let key = (self.id.to_string(), on.ticker.clone(), self.main.to_string());
        let Some((bid, ask)) = self.shelf.pairs.lock().unwrap().get(&key).copied().filter(|_| self.dex) else {
            return RateBound::na("venue", "биржа");
        };
        RateBound::Bound(DexBound { rho: if side == Side::Buy { Decimal::ONE / ask } else { bid }, pools: 1, hops: 1, ..Default::default() })
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        *self.shelf.moves.lock().unwrap() += usize::from(arb::gateway::quote_stage::is_final());
        Ok(vec![Cost::new(CostKind::TransferGas, self.gas.1, self.gas.0, false)])
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        let row = |t: &str| Balance { venue: self.id(), asset: t.into(), free: Decimal::from(DEEP), locked: Decimal::ZERO };
        Ok(["USDT", "USDC", "FDUSD", self.gas.0].map(row).to_vec())
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.shelf.orders.lock().unwrap().push((req, tip_budget::current()));
        unused()
    }
    async fn dex_presell(&self, req: &TradeRequest) -> GatewayResult<PresellOutcome> {
        self.shelf.presold.lock().unwrap().push(req.clone());
        let Some(price) = *self.shelf.presell.lock().unwrap() else { return unused() };
        let out = req.qty * price;
        Ok(PresellOutcome::Done(Box::new(DexPresell {
            wallet: "0x01".into(), form: "прямой".into(), block: 1, coins: req.qty, out, expected: out, min_legs: vec![out], funding: None, gas_swap: 1, by_quoter: None,
        })))
    }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> { unused() }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    /// Знаки токена в сети: у монет стенда — 18, множителя нет.
    async fn settlement_profile(&self, _: alloy_primitives::Address) -> GatewayResult<(u64, u8, Option<Decimal>)> { Ok((1, 18, None)) }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { *self.shelf.nets_asked.lock().unwrap() += 1; unused() }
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
    /// Бот сети `net`, основная валюта бирж `main`; `list` — список валют обеих бирж (пусто — списка нет); K — RATES.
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
            let shop = Shop { id, dex, main: if dex { net.d } else { main }, gas: (net.gas.0, d(net.gas.3)), shelf: desk.shelf.clone() };
            desk.core.inner.deps.gw.register(Arc::new(shop)).await;
        }
        for id in ["bingx", "mexc"].into_iter().filter(|_| !list.is_empty()) {
            let at = || Scope::Venue(id.into());
            set(&desk.core, "venue.quote_list", at(), json!(list)).await;
            set(&desk.core, "venue.quote_k_manual", at(), json!(true)).await;
            let (_, usdc, fdusd) = RATES.into_iter().find(|(x, ..)| *x == id).unwrap();
            let k: Vec<String> = [("USDC", usdc), ("FDUSD", fdusd)].into_iter().filter(|(c, _)| list.contains(c)).map(|(c, k)| format!("{c} {k}")).collect();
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
        *desk.shelf.swap_gas.lock().unwrap() = Some(d(net.gas.2));
        // Монета газа торгуется на bingx к его основной валюте; цена в USDT одна и та же.
        let k = if main == "USDC" { d(RATES[0].1) } else { Decimal::ONE };
        desk.price("bingx", net.gas.0, main, &(d(net.gas.1) / k).to_string());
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
        for (name, x) in [("exec.dex_slippage_pct", json!("0.5")), ("dex.gas_ticker", json!(self.net.gas.0)), ("venue.quote_asset", json!(self.net.d))] {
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

    /// Биржа сама проверяет сумму ордера продажи: не меньше `min` в валюте пары.
    pub fn least(&self, min: &str) {
        *self.shelf.least.lock().unwrap() = Some(d(min));
    }

    /// Какие ордера ей показали с прошлого вызова: валюта пары и сумма.
    pub fn judged(&self) -> Vec<(String, Decimal)> {
        std::mem::take(&mut self.shelf.judged.lock().unwrap())
    }

    /// Сколько раз у бирж спросили справочник сетей.
    pub fn nets_asked(&self) -> usize {
        *self.shelf.nets_asked.lock().unwrap()
    }

    /// Придержать цену монеты за `cur`, пропустив `skip` таких вопросов. Возвращает: «вопрос пришёл» и «отпустить».
    pub fn hold(&self, cur: &'static str, skip: usize) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let ((came, arrived), (go, gate)) = (oneshot::channel(), oneshot::channel());
        *self.shelf.hold.lock().unwrap() = Some((cur, skip, came, gate));
        (arrived, go)
    }

    /// Чем биржа берёт комиссию пар обмена.
    pub fn fee(&self, id: &'static str, fee: Fee) {
        self.shelf.fees.lock().unwrap().insert(id, fee);
    }

    /// Газ одного обмена на кошельке, в монете сети.
    pub fn swap_gas(&self, gas: &str) {
        *self.shelf.swap_gas.lock().unwrap() = Some(d(gas));
    }

    /// Больше этого кошелёк валюту не меняет.
    pub fn wall(&self, max: &str) {
        *self.shelf.wall.lock().unwrap() = Some(d(max));
    }

    /// Цена обмена на кошельке падает на `step` за каждую единицу объёма.
    pub fn slope(&self, step: &str) {
        *self.shelf.slope.lock().unwrap() = d(step);
    }

    /// На объём `qty` (до копеек) кошелёк обмен не считает.
    pub fn mute(&self, qty: Decimal) {
        *self.shelf.mute.lock().unwrap() = Some(qty.round_dp(2));
    }

    /// Больше `max` кошелёк валюту не обменяет: отвечает, на сколько хватает.
    pub fn thin(&self, max: &str) {
        *self.shelf.thin.lock().unwrap() = Some(d(max));
    }

    /// Сверх `from` каждая единица обмена на кошельке дешевле на `step`.
    pub fn cliff(&self, from: &str, step: &str) {
        *self.shelf.cliff.lock().unwrap() = Some((d(from), d(step)));
    }

    /// Цена пар обмена бирж хуже на `step` за каждую единицу объёма.
    pub fn bend(&self, step: &str) {
        *self.shelf.bend.lock().unwrap() = d(step);
    }

    /// Выход предпроверки продажи на DEX за монету — в валюте, за которую продаём.
    pub fn presell(&self, price: &str) {
        *self.shelf.presell.lock().unwrap() = Some(d(price));
    }

    pub fn presold(&self) -> Vec<TradeRequest> {
        self.shelf.presold.lock().unwrap().clone()
    }

    /// Ордера, дошедшие до площадок, и бюджет чаевых каждого.
    pub fn orders(&self) -> Vec<(TradeRequest, Option<ProfitBudget>)> {
        self.shelf.orders.lock().unwrap().clone()
    }

    /// Объёмы обмена на кошельке с прошлого вызова.
    pub fn sized(&self) -> Vec<Decimal> {
        std::mem::take(&mut self.shelf.sized.lock().unwrap())
    }

    /// Цена пары сменится сразу после первого ответа окончательному расчёту.
    pub fn flip(&self, id: &str, base: &str, cur: &str, price: &str) {
        *self.shelf.flip.lock().unwrap() = Some(((id.into(), base.into(), cur.into()), d(price)));
    }

    /// Живая окончательная котировка пары отвечает отказом.
    pub fn shut(&self, id: &str, base: &str, cur: &str) {
        *self.shelf.shut.lock().unwrap() = Some((id.into(), base.into(), cur.into()));
    }

    /// Вопросы о ценах с прошлого вызова.
    pub fn asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.shelf.asked.lock().unwrap())
    }

    /// Вопросы окончательного расчёта о газе перевода с прошлого вызова.
    pub fn moves(&self) -> usize {
        std::mem::take(&mut self.shelf.moves.lock().unwrap())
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

    /// Пулов этой пары у площадки больше нет.
    pub fn no_price(&self, id: &str, base: &str, cur: &str) {
        self.shelf.pairs.lock().unwrap().remove(&(id.to_string(), base.to_string(), cur.to_string()));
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
        // Цена продажи — в валюте сети, как на экране: точность здесь не важна, она задаёт только верхний объём.
        let sell_px = ask * d("1.02");
        let prices = Prices { buy: ask, sell: sell_px, venue_sale: None, fees_pct: Decimal::ZERO, qty: Decimal::ONE, buy_at: at, sell_at: at, own: None };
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
