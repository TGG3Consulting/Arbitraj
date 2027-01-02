//! Файл: tests/multicur_sell_common/mod.rs
//! Что делает: решение 770 — стенд продажи: bingx торгует монетой в двух парах, к USDT и к USDC, и у каждой свой стакан, свои ордера и свой
//! кадр (его время тест может остановить). Цены и K СОСТАВЛЕНЫ, ответы — по контракту шлюза; снимок валют сделки тест ставит сам: вход за вторую
//! валюту до пакета П7.5 закрыт.
//! Кто вызывает: tests/multicur_sell_770.rs. От чего зависит: tests/deod_661_common, arb::core, arb::gateway.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::Address;
use arb::core::cash_rate_job;
use arb::core::deal::Deal;
use arb::core::deal_cash::{DealCash, Rate};
use arb::core::op_error::OpError;
use arb::core::sell_turn;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::gateway::frozen::{FrozenBook, QuoteSnapshot};
use arb::gateway::sell_band::SellBand;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::{mpsc, oneshot};

use crate::deod_661_common::shop::{Bids, Shop, State};
use crate::deod_661_common::{COIN, Stand, asset, d, pair, stand, v};

pub const BASE: Cash = Cash::Base;

pub fn usdc() -> Cash {
    Cash::Named("USDC".into())
}

fn cur(c: &Cash) -> String {
    match c {
        Cash::Named(t) => t.to_string(),
        Cash::Token(x) => x.0.to_string(),
        Cash::Base => "USDT".into(),
    }
}

/// Очередь продаж и замки счёта — общие на процесс, а монета у тестов одна: тесты идут по одному.
static ONE: Mutex<()> = Mutex::new(());

/// Тело теста на большом стеке, по одному в процессе.
pub fn alone<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let _turn = ONE.lock().unwrap_or_else(|p| p.into_inner());
    crate::deod_661_common::big(body);
}

/// USDC сети — за неё DEX продаёт монету.
pub fn token() -> Asset {
    Asset { chain: None, ticker: "USDC".into(), contract: Some(Address::repeat_byte(0xcc)) }
}

/// Ордер (или вопрос о стакане) пришёл (первый конец) и ждёт разрешения (второй).
type Gate = Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>;

async fn held(gate: &Mutex<Gate>) {
    let gate = gate.lock().unwrap().take();
    if let Some((came, go)) = gate {
        let _ = came.send(());
        let _ = go.await;
    }
}

/// Настоящий выход продажи — долями обещанного.
#[derive(Debug, Clone, Copy)]
pub struct Real {
    /// Что видит проба до отправки.
    pub probe: Decimal,
    /// Что останется при налоге, наблюдённом в сети: граница — меньшее из двух.
    pub net: Decimal,
    /// Продаёт Universal Router: факта пробы (решение 526) он не пишет.
    pub router: bool,
}

impl Real {
    pub fn of(probe: &str, net: &str, router: bool) -> Real {
        Real { probe: d(probe), net: d(net), router }
    }
}

/// Площадка с двумя парами монеты.
#[derive(Clone)]
pub struct Pairs {
    pub main: Shop,
    pub second: Shop,
    /// Остановленное время кадра пары. Нет — кадр всегда новый.
    pub frame: Arc<Mutex<HashMap<String, DateTime<Utc>>>>,
    /// Коридор продажи пары.
    pub floor: Arc<Mutex<HashMap<String, SellBand>>>,
    pub gate: Arc<Mutex<Gate>>,
    /// То же на снимке стакана.
    pub look: Arc<Mutex<Gate>>,
    /// DEX: маршрут каждой котировки и квитанция каждой продажи.
    pub mined: Arc<Mutex<Option<(DexRoute, ChainTx)>>>,
    /// DEX: за что спрашивали котировку, по порядку.
    pub asked: Arc<Mutex<Vec<String>>>,
    /// Котировка за эту валюту не отвечает этим кодом.
    pub no: Arc<Mutex<HashMap<String, ErrorCode>>>,
    /// Ордера за эту валюту отклоняются до отправки — по одному коду на ордер.
    pub fail: Arc<Mutex<HashMap<String, VecDeque<ErrorCode>>>>,
    /// Цена, по которой биржа продаёт USDC за USDT (пара обмена). None — пары нет.
    pub swap: Arc<Mutex<Option<Decimal>>>,
    /// Газ каждой продажи на DEX, в USDT. None — не называется.
    pub gas: Arc<Mutex<Option<Decimal>>>,
    /// Что площадка ответит на вопрос о цене за USDC после первого же отклонённого ордера за неё.
    pub then: Arc<Mutex<Option<ErrorCode>>>,
    /// Цена, по которой биржа берёт USDC за USDT. None — покупателей нет.
    pub bid: Arc<Mutex<Option<Decimal>>>,
    /// Кадр этой пары не отдаётся: код отказа; None — ответа нет совсем. И по REST тоже.
    pub mute: Arc<Mutex<HashMap<String, Option<ErrorCode>>>>,
    /// Глубина этой валюты, что бы ни отвечала котировка. Нет — по котировке.
    pub fills: Arc<Mutex<HashMap<String, Decimal>>>,
    /// Сколько раз стакан просили по REST.
    pub rests: Arc<Mutex<usize>>,
    /// Чем кончилась продажа, исход которой был неизвестен. None — площадка искать не умеет.
    pub found: Arc<Mutex<Option<TradeResult>>>,
    /// DEX: сколько продажа за эту валюту даёт на деле. Нет — ровно обещанное котировкой.
    pub real: Arc<Mutex<HashMap<String, Real>>>,
    /// Бюджет чаевых каждого ордера: прибыль.
    pub tips: Arc<Mutex<Vec<Option<Decimal>>>>,
}

impl Pairs {
    fn new(main: &Shop, second: Bids) -> Pairs {
        let second = Shop(Arc::new(State {
            id: main.0.id,
            kind: main.0.kind,
            bids: Mutex::new(second),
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
        }));
        Pairs { main: main.clone(), second, frame: Default::default(), floor: Default::default(), gate: Default::default(), look: Default::default(), mined: Default::default(), asked: Default::default(), no: Default::default(), fail: Default::default(), swap: Default::default(), gas: Default::default(), then: Default::default(), bid: Default::default(), mute: Default::default(), fills: Default::default(), rests: Default::default(), found: Default::default(), real: Default::default(), tips: Default::default() }
    }

    pub fn of(&self, c: &Cash) -> &Shop {
        if c.is_base() { &self.main } else { &self.second }
    }

    fn frozen(&self, on: &Pair, side: Side) -> FrozenBook {
        let mut b = self.of(on.cash()).frozen(on.asset(), side);
        b.book.cash = on.cash().clone();
        if let Some(at) = self.frame.lock().unwrap().get(&cur(on.cash())) {
            (b.book.received_at, b.taken_at) = (*at, *at);
        }
        b
    }

    async fn muted(&self, a: &Pair) -> GatewayResult<()> {
        let code = self.mute.lock().unwrap().get(&cur(a.cash())).copied();
        match code {
            None => Ok(()),
            Some(Some(code)) => Err(GatewayError::new(code, Some(self.id()), "составлено: кадра нет")),
            Some(None) => std::future::pending().await,
        }
    }

    /// Пере-замер, как у своих сборщиков DEX (venues/bsc_dex/exec/executor/remeasure.rs, exec/ur_remeasure.rs). Проба меньше худшей цены ордера — продают, только если граница (меньшее из пробы и выхода при
    /// налоге сети) не ниже порога ядра; иначе отказ до отправки: у исполнителя — с фактом пробы, у обоих — с меткой границы, её ставит их же код (bounded).
    fn measured(&self, req: TradeRequest, x: Real) -> GatewayResult<TradeResult> {
        let (shop, unit) = (self.of(&req.cash), cur(&req.cash));
        let model = shop.0.bids.lock().unwrap()[0].price * req.qty;
        let share = x.probe.min(x.net);
        let (real, bound) = (model * x.probe, model * share);
        let passes = req.remeasure.as_ref().is_some_and(|r| bound >= r.floor);
        if real < req.worst_price.get() * req.qty && !passes {
            shop.0.orders.lock().unwrap().push((req.clone(), false));
            let probe = arb::gateway::sell_probe::SellProbe { min_out: true, real_out: Some(real), model, unit: unit.clone(), block: 1, ts: 1 };
            let text = if x.router { "составлено, повтор не сделан: мало на выходе".to_string() } else { format!("составлено, повтор не сделан: {}", probe.text(&[model])) };
            let e = GatewayError::new(ErrorCode::NoRoute, Some(self.id()), text);
            return Err(match &req.remeasure {
                Some(rm) => arb::venues::bsc_dex::exec::executor::remeasure::bounded(e, rm, bound, &[(model, Decimal::ZERO)], &unit),
                None => e,
            });
        }
        let scale = |k: Decimal| shop.0.bids.lock().unwrap().iter_mut().for_each(|l| l.price *= k);
        scale(share);
        let sold = self.order(TradeRequest { worst_price: OwnPx::for_test(Decimal::ZERO), ..req }, false);
        scale(Decimal::ONE / share);
        sold
    }

    fn order(&self, req: TradeRequest, market: bool) -> GatewayResult<TradeResult> {
        let second = !req.cash.is_base();
        let r = self.of(&req.cash).order(req, market);
        // Монеты у биржи одни на обе пары.
        if let (true, Ok(x)) = (second, &r) {
            *self.main.0.coin.lock().unwrap() -= x.filled_qty;
        }
        r
    }
}

#[async_trait::async_trait]
impl Venue for Pairs {
    fn id(&self) -> VenueId {
        self.main.id()
    }
    fn kind(&self) -> VenueKind {
        self.main.kind()
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, a: &Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.asked.lock().unwrap().push(cur(a.cash()));
        if let Some(code) = self.no.lock().unwrap().get(&cur(a.cash())).copied() {
            return Err(GatewayError::new(code, Some(self.id()), "составлено: котировки нет"));
        }
        let route = self.mined.lock().unwrap().as_ref().map(|x| x.0.clone());
        let mut q = self.frozen(a, side).price(qty);
        q.costs.extend(self.gas.lock().unwrap().map(|x| Cost::new(CostKind::Gas, x, String::from("USDT"), false)));
        Ok(Quote { route, ..q })
    }
    async fn quote_fills(&self, a: &Pair, side: Side, qty: Decimal) -> GatewayResult<Decimal> {
        let set = self.fills.lock().unwrap().get(&cur(a.cash())).copied();
        match set {
            Some(x) => Ok(x.min(qty)),
            None => self.quote(a, side, qty).await.map(|q| q.fillable_qty),
        }
    }
    fn deeper(&self, seen: usize, rest: bool) -> arb::gateway::deep_book::Deeper {
        self.main.0.deep.deeper(seen, rest)
    }
    /// Знаков у USDC сети — 6, у остальных токенов — 18.
    async fn settlement_profile(&self, a: Address) -> GatewayResult<(u64, u8, Option<Decimal>)> {
        Ok((1, if Some(a) == token().contract { 6 } else { 18 }, None))
    }
    async fn quote_snapshot(&self, a: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        if let (Some(price), "USDC") = (*self.swap.lock().unwrap(), a.asset().ticker.as_str()) {
            let mut b = self.main.frozen(a.asset(), side);
            // Ноль — продавцов нет: цены обмена не назвать.
            let asks = (!price.is_zero()).then(|| PriceLevel { price, qty: Decimal::from(1_000_000) });
            let bids = self.bid.lock().unwrap().map(|price| PriceLevel { price, qty: Decimal::from(1_000_000) });
            (b.book.bids, b.book.asks) = (bids.into_iter().collect(), asks.into_iter().collect());
            return Ok(Arc::new(b));
        }
        held(&self.look).await;
        self.muted(a).await?;
        *self.of(a.cash()).0.quotes.lock().unwrap() += 1;
        Ok(Arc::new(self.frozen(a, side)))
    }
    async fn quote_rest(&self, a: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        *self.rests.lock().unwrap() += 1;
        self.muted(a).await?;
        Ok(Arc::new(self.frozen(a, side)))
    }
    async fn sell_band(&self, a: &Pair) -> GatewayResult<Option<SellBand>> {
        Ok(self.floor.lock().unwrap().get(&cur(a.cash())).cloned())
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        held(&self.gate).await;
        self.tips.lock().unwrap().push(arb::gateway::tip_budget::current().map(|b| b.profit_usdt));
        let no = self.fail.lock().unwrap().get_mut(&cur(&req.cash)).and_then(VecDeque::pop_front);
        if let Some(code) = no {
            let shop = self.of(&req.cash).0.clone();
            if matches!(req.cash, Cash::Token(_)) && let Some(no) = self.then.lock().unwrap().take() {
                self.no.lock().unwrap().insert(cur(&req.cash), no);
            }
            shop.orders.lock().unwrap().push((req, false));
            if let Some(next) = shop.after_order.lock().unwrap().pop_front() {
                *shop.bids.lock().unwrap() = next;
            }
            return Err(GatewayError::new(code, Some(self.id()), "составлено: до отправки"));
        }
        let real = self.real.lock().unwrap().get(&cur(&req.cash)).copied();
        if let Some(real) = real {
            return self.measured(req, real);
        }
        let tx = self.mined.lock().unwrap().as_ref().map(|x| x.1.clone());
        self.order(req, false).map(|r| TradeResult { chain: tx.or(r.chain.clone()), ..r })
    }
    async fn resolve_trade(&self, _: TradeRequest, _: &arb::gateway::pending::PendingRef) -> GatewayResult<Option<TradeResult>> {
        let found = self.found.lock().unwrap().take();
        found.map(Some).ok_or_else(|| GatewayError::new(ErrorCode::NotApplicable, Some(self.id()), "составлено: искать не умеет"))
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.order(req, true)
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.main.balances().await
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        self.main.withdraw(req).await
    }
    async fn withdrawal_status(&self, id: &str) -> GatewayResult<Transfer> {
        self.main.withdrawal_status(id).await
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        self.main.check_connection().await
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        self.main.coin_networks().await
    }
    async fn subscribe_market(&self, a: Vec<Pair>, loaded: Vec<String>, tx: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        self.main.subscribe_market(a, loaded, tx).await
    }
    async fn deposit_address(&self, a: &Asset, net: &str) -> GatewayResult<String> {
        self.main.deposit_address(a, net).await
    }
    async fn deposit_status(&self, a: &Asset, hash: &str) -> GatewayResult<Transfer> {
        self.main.deposit_status(a, hash).await
    }
    async fn withdraw_cost(&self, a: &Asset, net: &str, qty: Decimal) -> GatewayResult<Vec<Cost>> {
        self.main.withdraw_cost(a, net, qty).await
    }
    async fn recheck_coins(&self, a: Vec<Asset>) -> GatewayResult<()> {
        self.main.recheck_coins(a).await
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        self.main.dex_families().await
    }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        self.main.send_channels().await
    }
    async fn check_send_channel(&self, x: &str) -> GatewayResult<ConnectionCheck> {
        self.main.check_send_channel(x).await
    }
}

pub struct Two {
    pub s: Stand,
    pub at: Pairs,
    pub dex: Pairs,
}

/// Стенд с двумя парами: стаканы `main` (USDT) и `second` (USDC), у биржи список USDT, USDC и K человека (пусто — K нет); монет — `coin`. DEX продаёт
/// монету за те же валюты по тем же ценам.
pub async fn two(name: &str, main: Bids, second: Bids, k: &str, coin: &str) -> Two {
    let s = stand(&format!("770-{name}"), main).await;
    *s.bingx.0.coin.lock().unwrap() = d(coin);
    let (at, dex) = (Pairs::new(&s.bingx, second.clone()), Pairs::new(&s.dex, second));
    *s.dex.0.bids.lock().unwrap() = s.bingx.0.bids.lock().unwrap().clone();
    for x in [&at, &dex] {
        s.core.inner.deps.gw.register(Arc::new(x.clone())).await;
    }
    s.set("dex.net_currency", Some("bsc_dex"), json!("USDT")).await;
    s.set("venue.quote_list", Some("bingx"), json!(["USDT", "USDC"])).await;
    s.set("venue.quote_k_manual", Some("bingx"), json!(true)).await;
    s.set("feed.stale_after_ms", Some("bingx"), json!(WAIT_MS)).await;
    cash_rate_job::start(&s.core).await;
    let mut rules = vec![pair(None), pair(None)];
    rules[1].cash = usdc();
    let ev = MarketEvent::SpotPairs { venue: v("bingx"), tickers: vec![COIN.into()], pairs: rules, loaded_at: Utc::now(), cut: vec![] };
    s.core.inner.market.write().unwrap().apply(ev);
    let t = Two { s, at, dex };
    if !k.is_empty() {
        t.k(k).await;
    }
    t.s.settled().await;
    // След продаж прошлого теста: очередь — общая на процесс.
    for at in ["bingx", "bsc_dex"] {
        sell_turn::take(&v(at), &asset()).await.seen();
    }
    t
}

/// Срок ожидания стакана после своей продажи (feed.stale_after_ms стенда). Параметр теста.
pub const WAIT_MS: u64 = 300;

/// Сделка со снимком валют: продаёт на bingx за `sell`, учёт в `unit`, K входа `k` (USDC к USDT).
pub fn listed(mut x: Deal, sell: Cash, unit: &str, k: &str) -> Deal {
    let at = Utc::now();
    x.cash = Some(Box::new(DealCash {
        unit: unit.into(),
        buy: unit.into(),
        // Кошелёк DEX берёт K биржи направления: её строка — и под его именем.
        k: ["bingx", "bsc_dex"].map(|x| Rate { venue: v(x), cur: "USDC".into(), k: d(k), manual: true, at }).to_vec(),
        main: vec![(v("bingx"), "USDT".into()), (v("bsc_dex"), unit.into())],
        sell: cur(&sell),
        dex_out: None,
        back: None,
        goes: None,
        unpriced: Decimal::ZERO,
        closing: None,
        steps: vec![],
        ways: vec![],
        moved: None,
        priors: vec![], swapped: vec![],
    }));
    x.direction.sell_cash = sell;
    x
}

/// Та же сделка куплена на bingx и продаётся на DEX — за USDC сети.
pub fn on_dex(mut x: Deal) -> Deal {
    (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bingx"), v("bsc_dex"), v("bsc_dex"));
    x.direction.sell_cash = BASE;
    let cash = x.cash.as_mut().unwrap();
    (cash.dex_out, cash.sell) = (Some(token()), "USDC".into());
    x
}

impl Two {
    /// Правила пар монеты на bingx: у пары к USDT — прежние, у пары к USDC — как задаст тест (None — её правил в памяти нет).
    pub fn rules(&self, second: Option<SpotPairState>) {
        let second = second.map(|p| SpotPairState { cash: usdc(), ..p });
        let pairs = [Some(pair(None)), second].into_iter().flatten().collect();
        let ev = MarketEvent::SpotPairs { venue: v("bingx"), tickers: vec![COIN.into()], pairs, loaded_at: Utc::now(), cut: vec![] };
        self.s.core.inner.market.write().unwrap().apply(ev);
    }

    /// Нынешний K биржи.
    pub async fn k(&self, k: &str) {
        self.s.set("venue.quote_k", Some("bingx"), json!([format!("USDC {k}")])).await;
        for _ in 0..500 {
            if self.s.core.inner.cash_rates.all().get(&v("bingx")).and_then(|m| m.get("USDC")).is_some_and(|r| r.k == d(k)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("K {k} не появился");
    }

    /// Ордера пары: (рыночный ли, количество, цена заявки, валюта запроса).
    pub fn sent(&self, c: &Cash) -> Vec<(bool, Decimal, Decimal, Cash)> {
        let all = self.at.of(c).0.orders.lock().unwrap();
        all.iter().map(|(r, m)| (*m, r.qty, r.worst_price.get(), r.cash.clone())).collect()
    }

    /// Кадр пары встал сейчас.
    pub fn stop(&self, c: &Cash) {
        self.at.frame.lock().unwrap().insert(cur(c), Utc::now());
    }

    /// Предупреждения «котировка не новее продажи».
    pub async fn warned(&self) -> Vec<String> {
        let all = self.s.core.inner.deps.journal.list(1000, None).await.unwrap();
        all.into_iter().rev().filter(|r| r.kind == "core.sell_turn").map(|r| r.message).collect()
    }

    /// Котировка продажи сделки под ходом очереди. Возвращает: предупреждение, если свежего кадра не дождалась.
    pub async fn quoted(&self, x: &Deal) -> Option<String> {
        let was = self.warned().await.len();
        let mut turn = arb::core::sell_turn::take(&x.at, x.held_asset()).await;
        arb::core::sell_turn_fresh::quote(&self.s.core, x, &mut turn).await.unwrap();
        drop(turn);
        let now = self.warned().await;
        assert!(now.len() <= was + 1, "{now:#?}");
        now.into_iter().nth(was)
    }

    /// Продажа сделки до конца обычным путём.
    pub async fn sell(&self, x: &Deal) {
        arb::core::ledger::save(&self.s.core, x).await;
        arb::core::sell::sell_or_stuck(&self.s.core, x.clone()).await;
    }

    /// Ордер сделки с заданным итогом — под отметкой и замком, как у продажи.
    pub async fn ends(&self, x: &Deal, r: Result<TradeResult, OpError>) {
        let _ = arb::core::credit_lock::selling(&self.s.core, x, async { r }).await;
    }

    /// Когда кончилась продажа пары, которую её стакан ещё не показал.
    pub fn ended(&self, c: &Cash) -> Option<DateTime<Utc>> {
        arb::core::sale_marks::ended(&self.s.core, &v("bingx"), &asset(), c)
    }
}
