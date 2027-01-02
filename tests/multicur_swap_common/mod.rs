//! Файл: tests/multicur_swap_common/mod.rs
//! Что делает: решение 770, П6.2 — биржа для проверки обмена валют: одна пара USDC/USDT, счёт, стакан, ордера с нашим ID, поиск ордера и заданные отказы.
//! Проверка механизма, не запись: ответы составлены по контракту шлюза, числа выдуманы. Ядро и сделки — tests/multicur_money_common.
//! Кто вызывает: tests/multicur_swap_770.rs, tests/multicur_swap_fail_770.rs, tests/multicur_swap_break_770.rs. От чего зависит: arb::core, arb::gateway.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use arb::core::Core;
use arb::core::cash_return_parts::{Spot, part};
use arb::core::cash_return_state::{Swap, UsdtReturn};
use arb::core::deal::Deal;
use arb::core::deal_cash::{DealCash, Goes, Rate};
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::gateway::frozen::{BookFee, FrozenBook, QuoteSnapshot};
use arb::gateway::order_proof::{OrderFound, OrderProof, OwnOrder};
use arb::gateway::pending::PendingRef;
use arb::settings::scope::Scope;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::{Notify, mpsc};

use crate::multicur_money_common::{d, deal, two, way};
use crate::multicur_net_common::ETHEREUM;
use crate::t533_common::{set, v};

/// Что биржа сделает со следующим ордером. Очередь пуста — исполнит по стакану.
#[derive(Clone, Debug)]
pub enum Act {
    /// Исполнит не больше этого количества.
    Part(&'static str),
    /// Ответ потерян; `placed` — ордер на бирже встал и исполнился.
    Lost { placed: bool },
    /// Отказ этим кодом. `unsent` — до отправки.
    No { code: ErrorCode, unsent: bool },
    /// Назовёт номер ордера, а с итогом подождёт open.
    Hang,
    /// Ответа ждём до open, и он — отказ этим кодом.
    HangNo(ErrorCode),
    /// Назовёт номер ордера и откажет этим кодом.
    Told(ErrorCode),
    /// То же, но откажет после open.
    ToldLate(ErrorCode),
    /// Ордер исполнится, а программа упадёт на его ответе.
    Panic,
    /// Ответила защита сайта: HTTP 403 без кода биржи.
    Wall,
}

/// Стакан потока.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stream {
    /// Кадр получен только что.
    Live,
    /// Последний кадр — этого времени.
    Since(chrono::DateTime<Utc>),
    /// Устарел: стакан — запросом.
    Stale,
}

/// Что биржа отвечает на вопрос «есть ли такой ордер».
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    /// Как есть.
    Truth,
    Absent,
    Fails,
    NotKnown,
}

pub struct State {
    pub free: HashMap<String, Decimal>,
    pub bids: Vec<(&'static str, &'static str)>,
    pub asks: Vec<(&'static str, &'static str)>,
    /// Лучшие цены покупателей после каждого следующего ордера.
    pub next_bids: VecDeque<&'static str>,
    pub stream: Stream,
    /// Что делает тест, когда биржа называет цену: ответ ещё не ушёл.
    pub priced: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Сколько раз стакан спросили запросом.
    pub rests: usize,
    /// Стакан запросом биржа не отдаёт.
    pub rest_fails: bool,
    /// Подготовка ордера отказывает этим кодом: правила цены биржи.
    pub prepare_no: Option<ErrorCode>,
    /// На чтение остатка отвечает защита сайта: HTTP 403, этим единым кодом.
    pub balance_wall: Option<ErrorCode>,
    /// Своя пауза адаптера: остаток не читают, в тексте — сколько осталось.
    pub balance_pause: bool,
    /// Биржа изменений баланса не присылает, что бы ни стояло в настройке.
    pub silent: bool,
    /// До этого времени ордера «нет», а потом — эти ответы по одному; кончились — как есть.
    pub told_absent: Option<(chrono::DateTime<Utc>, VecDeque<Ask>)>,
    /// Ставка комиссии и монета (None — получаемая).
    pub fee: (Decimal, Option<&'static str>),
    pub acts: VecDeque<Act>,
    /// Дошедшие до биржи ордера.
    pub orders: Vec<(chrono::DateTime<Utc>, TradeRequest)>,
    /// Свой ID → номер и итог.
    pub known: HashMap<String, (String, TradeResult)>,
    /// Находит ли биржа ордер по своему ID.
    pub finds: bool,
    /// Запись с нашим ID — не наш ордер (gateway/own_op.rs): искать нечем.
    pub foreign: bool,
    /// На поиск ордера биржа отвечает: отклонён этим кодом.
    pub verdict: Option<ErrorCode>,
    /// Об ордерах биржа не отвечает, когда их уже столько; 0 — отвечает.
    pub deaf: usize,
    pub ask: Ask,
    /// Отдельный вопрос об ордере по своему ID (Venue::own_order); None — у биржи его нет. Общий поиск такой биржи сбой прячет: отвечает «не найден».
    pub own: Option<Ask>,
    pub proof: Option<OrderProof>,
    pub account: Option<&'static str>,
    /// Сколько раз спросили: find_order, resolve_trade, остатки.
    pub asked: [usize; 3],
    pub refs: Vec<Option<String>>,
    /// Свои ID, о которых спрашивал общий поиск.
    pub searched: Vec<String>,
    pub ids: usize,
}

#[derive(Clone)]
pub struct Bank {
    pub id: &'static str,
    state: Arc<Mutex<State>>,
    open: Arc<Notify>,
}

impl Bank {
    pub fn new(id: &'static str) -> Bank {
        let state = State {
            free: HashMap::new(),
            bids: vec![("0.9999", "1000000")],
            asks: vec![("1.0001", "1000000")],
            next_bids: VecDeque::new(),
            stream: Stream::Live,
            priced: None,
            rests: 0,
            rest_fails: false,
            prepare_no: None,
            balance_wall: None,
            balance_pause: false,
            silent: false,
            told_absent: None,
            fee: (Decimal::ZERO, None),
            acts: VecDeque::new(),
            orders: vec![],
            known: HashMap::new(),
            finds: true,
            foreign: false,
            verdict: None,
            deaf: 0,
            ask: Ask::Truth,
            own: None,
            proof: None,
            account: Some("счёт-1"),
            asked: [0; 3],
            refs: vec![],
            searched: vec![],
            ids: 0,
        };
        Bank { id, state: Arc::new(Mutex::new(state)), open: Arc::default() }
    }

    pub fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn put(&self, cur: &str, sum: &str) {
        self.st().free.insert(cur.into(), d(sum));
    }

    pub fn act(&self, all: &[Act]) {
        self.st().acts.extend(all.iter().cloned());
    }

    /// Количества дошедших ордеров.
    pub fn sent(&self) -> Vec<Decimal> {
        self.st().orders.iter().map(|(_, r)| r.qty).collect()
    }

    /// Дошло ордеров, выдано ID, спрошено об итоге. Одним замком: второй `st()` в том же выражении повис бы.
    pub fn count(&self) -> (usize, usize, usize) {
        let s = self.st();
        (s.orders.len(), s.ids, s.asked[1])
    }

    /// Отпускает задержанный ответ.
    pub fn open(&self) {
        self.open.notify_one();
    }

    fn fail(&self, code: ErrorCode, text: &str) -> GatewayError {
        GatewayError::new(code, Some(v(self.id)), format!("составлено: {text}"))
    }

    /// Исполняет IOC по стакану, не больше `most`, и двигает деньги.
    fn fill(&self, req: &TradeRequest, most: Option<Decimal>) -> TradeResult {
        let mut s = self.st();
        let buy = req.side == Side::Buy;
        let rows = if buy { s.asks.clone() } else { s.bids.clone() };
        let (mut left, mut qty, mut sum) = (req.qty.min(most.unwrap_or(req.qty)), Decimal::ZERO, Decimal::ZERO);
        for (px, there) in rows {
            let px = d(px);
            if (buy && px > req.worst_price.get()) || (!buy && px < req.worst_price.get()) {
                break;
            }
            let x = left.min(d(there));
            (left, qty, sum) = (left - x, qty + x, sum + x * px);
        }
        let (give, take) = if buy { (("USDT", sum), ("USDC", qty)) } else { (("USDC", qty), ("USDT", sum)) };
        let (rate, coin) = s.fee;
        let coin = coin.unwrap_or(take.0);
        let fee = if coin == give.0 { give.1 * rate } else { take.1 * rate };
        *s.free.entry(give.0.into()).or_default() -= give.1;
        *s.free.entry(take.0.into()).or_default() += take.1;
        *s.free.entry(coin.into()).or_default() -= fee;
        let status = match qty {
            q if q.is_zero() => TradeStatus::NotFilled,
            q if q == req.qty => TradeStatus::Filled,
            _ => TradeStatus::PartiallyFilled,
        };
        let r = TradeResult {
            request: req.clone(),
            status,
            filled_qty: qty,
            avg_price: sum.checked_div(qty).unwrap_or_default(),
            fees: Fee::single(fee, coin),
            venue_ref: format!("n{}", s.known.len() + 1),
            chain: None,
            finished_at: Utc::now(),
            executor: None,
        };
        s.known.insert(req.client_id.clone().unwrap(), (r.venue_ref.clone(), r.clone()));
        r
    }

    /// Стакан с кадром этого времени.
    fn snap(&self, side: Side, received_at: chrono::DateTime<Utc>) -> QuoteSnapshot {
        self.snap_of(&Pair::for_test(&base(), Cash::Base), side, received_at)
    }

    fn snap_of(&self, on: &Pair, side: Side, received_at: chrono::DateTime<Utc>) -> QuoteSnapshot {
        let s = self.st();
        let rows = |all: &[(&str, &str)]| all.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect::<Vec<_>>();
        let (asset, cash) = (on.asset().clone(), on.cash().clone());
        let quote = if let Cash::Named(t) = &cash { t.to_string() } else { "USDT".to_string() };
        let coin = s.fee.1.unwrap_or(if side == Side::Buy { &asset.ticker } else { &quote });
        let fee = BookFee { rate: s.fee.0, per_coin: coin == "USDC", asset: coin.into(), paid_in: None };
        let book = OrderBook { venue: v(self.id), asset: asset.clone(), bids: rows(&s.bids), asks: rows(&s.asks), exchange_time: None, received_at, cash };
        Arc::new(FrozenBook { venue: v(self.id), asset, side, book, fee, taken_at: Utc::now() })
    }

    /// Ордер дошёл: записан, а за ним — следующая лучшая цена.
    fn came(&self, req: TradeRequest) {
        let mut s = self.st();
        s.orders.push((Utc::now(), req));
        if let Some(px) = s.next_bids.pop_front() {
            s.bids = vec![(px, "1000000")];
        }
    }
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

fn base() -> Asset {
    Asset { ticker: "USDC".into(), chain: None, contract: None }
}

#[async_trait::async_trait]
#[rustfmt::skip]
impl Venue for Bank {
    fn id(&self) -> VenueId { v(self.id) }
    fn kind(&self) -> VenueKind { VenueKind::Cex }
    fn swap_account(&self) -> GatewayResult<String> {
        self.st().account.map(str::to_string).ok_or_else(|| self.fail(ErrorCode::NotConfigured, "счёт не назван"))
    }
    fn order_proof(&self) -> Option<OrderProof> { self.st().proof }
    async fn quote_snapshot(&self, on: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        // Третья валюта, FDUSD, есть только в тестах, которые её заводят; цена у всех пар одна.
        let known = [("USDC", Cash::Base), ("USDC", Cash::Named("FDUSD".into())), ("FDUSD", Cash::Base)];
        assert!(known.iter().any(|(t, cash)| on.asset().ticker == *t && on.cash() == cash), "пара обмена: {on:?}");
        // Одним замком: второй `st()` в том же выражении ждал бы первого вечно. Хук — уже без замка.
        let (stream, priced) = {
            let s = self.st();
            (s.stream, s.priced.clone())
        };
        priced.iter().for_each(|f| f());
        match stream {
            Stream::Live => Ok(self.snap_of(on, side, Utc::now())),
            Stream::Since(at) => Ok(self.snap_of(on, side, at)),
            Stream::Stale => Err(self.fail(ErrorCode::StaleData, "стакан устарел")),
        }
    }
    async fn quote_rest(&self, _: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.st().rests += 1;
        if self.st().rest_fails { return Err(self.fail(ErrorCode::Unreachable, "стакан не отдан")); }
        Ok(self.snap(side, Utc::now()))
    }
    fn silent_balance(&self) -> bool { self.st().silent }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        let mut s = self.st();
        s.asked[2] += 1;
        if let Some(code) = s.balance_wall { return Err(self.fail(code, "HTTP 403").with_raw("<html>")); }
        if s.balance_pause { return Err(self.fail(ErrorCode::RateLimited, &format!("пауза — ещё {} мс", 9_000 - s.asked[2]))); }
        Ok(s.free.iter().map(|(t, free)| Balance { venue: v(self.id), asset: t.clone(), free: *free, locked: Decimal::ZERO }).collect())
    }
    async fn prepare_order(&self, mut req: TradeRequest) -> GatewayResult<(TradeRequest, PendingRef)> {
        let mut s = self.st();
        if let Some(code) = s.prepare_no { return Err(self.fail(code, "цена вне правил биржи")); }
        s.ids += 1;
        let id = req.client_id.clone().unwrap_or_else(|| format!("{}-{}", self.id, s.ids));
        req.client_id = Some(id.clone());
        Ok((req.clone(), PendingRef::order("USDCUSDT", &id, req.qty, &req.cash)))
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        let act = self.st().acts.pop_front();
        if let Some(Act::No { code, unsent }) = act {
            if !unsent { self.came(req); }
            let e = self.fail(code, "отказ");
            return Err(if unsent { e.before_send() } else { e.with_raw("{}") });
        }
        // Исполнит по стакану, который был до ордера.
        let filled = |most: Option<Decimal>| {
            let r = self.fill(&req, most);
            self.came(req.clone());
            r
        };
        let found = PendingRef::order("USDCUSDT", req.client_id.as_deref().unwrap(), req.qty, &req.cash);
        let lost = || self.fail(ErrorCode::OutcomeUnknown, "ответ потерян").pending(found.clone());
        match act {
            Some(Act::Lost { placed }) => {
                if placed { filled(None); } else { self.came(req.clone()); }
                Err(lost())
            }
            Some(Act::Hang) => {
                let r = filled(None);
                arb::gateway::order_mark::placed(&r.venue_ref);
                self.open.notified().await;
                Ok(r)
            }
            Some(Act::HangNo(code)) => {
                self.came(req.clone());
                self.open.notified().await;
                Err(self.fail(code, "отказ").with_raw("{}"))
            }
            Some(Act::Wall) => {
                self.came(req.clone());
                Err(self.fail(ErrorCode::RateLimited, "HTTP 403").with_raw("<html>"))
            }
            Some(Act::Told(code)) => {
                self.came(req.clone());
                arb::gateway::order_mark::placed("n-отказ");
                Err(self.fail(code, "отказ").with_raw("{}"))
            }
            Some(Act::ToldLate(code)) => {
                self.came(req.clone());
                arb::gateway::order_mark::placed("n-отказ");
                self.open.notified().await;
                Err(self.fail(code, "отказ").with_raw("{}"))
            }
            Some(Act::Panic) => {
                filled(None);
                panic!("составлено: ошибка программы на ответе биржи");
            }
            Some(Act::Part(most)) => Ok(filled(Some(d(most)))),
            Some(Act::No { .. }) | None => {
                let r = filled(None);
                arb::gateway::order_mark::placed(&r.venue_ref);
                Ok(r)
            }
        }
    }
    async fn find_order(&self, p: &PendingRef, _: chrono::DateTime<Utc>) -> GatewayResult<OrderFound> {
        let mut s = self.st();
        s.asked[0] += 1;
        let told = match &mut s.told_absent {
            Some((from, _)) if Utc::now() < *from => Some(Ask::Absent),
            Some((_, all)) => all.pop_front(),
            None => None,
        };
        match told.unwrap_or(s.ask) {
            Ask::Absent => Ok(OrderFound::Absent),
            Ask::Fails => Err(self.fail(ErrorCode::BadResponse, "не прочитали")),
            Ask::NotKnown => Err(self.fail(ErrorCode::NotApplicable, "ответ «ордера нет» не подтверждён")),
            Ask::Truth => Ok(match s.known.get(p.client_id.as_deref().unwrap()).filter(|_| s.finds) {
                Some((id, _)) => OrderFound::There(id.clone()),
                None => OrderFound::Absent,
            }),
        }
    }
    async fn own_order(&self, p: &PendingRef) -> GatewayResult<OwnOrder> {
        let s = self.st();
        match s.own {
            None => Err(self.fail(ErrorCode::NotApplicable, "такого вопроса нет")),
            Some(Ask::Absent) => Ok(OwnOrder::Absent),
            Some(Ask::Fails) => Err(self.fail(ErrorCode::RateLimited, "лимит запросов")),
            Some(Ask::NotKnown) => Ok(OwnOrder::Unnamed("код 777: непонятно".into())),
            Some(Ask::Truth) => Ok(match s.known.get(p.client_id.as_deref().unwrap()).filter(|_| s.finds) {
                Some((id, _)) => OwnOrder::There(id.clone()),
                None => OwnOrder::Absent,
            }),
        }
    }
    async fn resolve_trade(&self, _: TradeRequest, p: &PendingRef) -> GatewayResult<Option<TradeResult>> {
        let mut s = self.st();
        s.asked[1] += 1;
        s.refs.push(p.venue_ref.clone());
        s.searched.push(p.client_id.clone().unwrap());
        if s.deaf > 0 && s.orders.len() >= s.deaf { return Err(self.fail(ErrorCode::RateLimited, "лимит запросов")); }
        if let Some(code) = s.verdict { return Err(self.fail(code, "ордер отклонён").with_raw("{}")); }
        if s.foreign { return Err(self.fail(ErrorCode::NotApplicable, "запись не подтверждена как наша")); }
        let by_id = s.known.get(p.client_id.as_deref().unwrap()).filter(|x| s.finds || p.venue_ref.as_ref() == Some(&x.0));
        Ok(by_id.map(|x| x.1.clone()))
    }
    async fn quote(&self, _: &Pair, _: Side, _: Decimal) -> GatewayResult<Quote> { unused() }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> { unused() }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<Pair>, _: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> { unused() }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}

/// Правила пары USDC/USDT.
pub fn rules(step: &str, min: &str) -> SpotPairState {
    serde_json::from_value(json!({
        "ticker": "USDC", "status": 1, "online": true, "api_buy": true, "api_sell": true, "step_size": step, "min_notional": min, "max_notional": null, "min_qty": null,
        "max_qty": null
    }))
    .unwrap()
}

/// Справочник пар биржи — в ядро, с толчком ждущим обменам, как после пересборки.
pub fn pairs(core: &Core, id: &str, all: Vec<SpotPairState>) {
    let mut m = core.inner.market.write().unwrap();
    m.apply(MarketEvent::SpotPairs { venue: v(id), tickers: vec!["USDC".into()], pairs: all, loaded_at: Utc::now(), cut: vec![] });
    m.apply(MarketEvent::Listed { venue: v(id), loaded: vec!["USDC".into()] });
    drop(m);
    core.inner.swaps.pairs();
}

/// Ядро с двумя биржами обмена: mexc и bingx, шаг 0,1, минимум 5; биржу спрашивают раз в 20 мс.
pub async fn stand(name: &str) -> (Core, Bank) {
    let (core, _) = two(name).await;
    let mut first = None;
    for id in ["mexc", "bingx"] {
        let bank = Bank::new(id);
        core.inner.deps.gw.register(Arc::new(bank.clone())).await;
        for (key, x) in [("venue.book_stale_ms", json!(60_000)), ("venue.order_poll_ms", json!(20)), ("venue.rate_limit_pause_ms", json!(20)), ("venue.balance_events", json!(true))] {
            set(&core, key, Scope::Venue(id.into()), x).await;
        }
        pairs(&core, id, vec![rules("0.1", "5")]);
        first.get_or_insert(bank);
    }
    (core, first.unwrap())
}

/// Обмен `amount` на mexc: give → take; `to` — куда едет часть (mexc — обмен на месте).
pub fn change(give: &str, take: &str, amount: &str, to: &str, step: Swap) -> UsdtReturn {
    UsdtReturn::Converting {
        amount: d(amount), give: give.into(), take: take.into(), at: v("mexc"), from: v("mexc"), to: v(to), cur: Some(take.into()), no: None, after: false, given: d("0"),
        got: d("0"), fee: d("0"), n: 0, burnt: 0, step,
    }
}

/// Закрытая сделка с этим возвратом: итог 10, K обеих валют на обеих биржах — 1.
pub fn sold(id: &str, back: UsdtReturn) -> Deal {
    let mut x = deal(id, way(Some(ETHEREUM.chain()), "bingx", "mexc"), vec![back]);
    x.dex_account = None;
    x.result_usd = Some(d("10"));
    let k = |at: &str, cur: &str| Rate { venue: v(at), cur: cur.into(), k: Decimal::ONE, manual: false, at: Utc::now() };
    x.cash = Some(Box::new(DealCash {
        unit: "USDT".into(),
        buy: "USDT".into(),
        k: vec![k("mexc", "USDC"), k("mexc", "USDT"), k("bingx", "USDC"), k("bingx", "USDT")],
        main: vec![(v("mexc"), "USDT".into()), (v("bingx"), "USDT".into())],
        sell: "USDC".into(),
        dex_out: None,
        back: None,
        goes: Some(Goes::Route),
        unpriced: Decimal::ZERO,
        closing: None,
        steps: vec![], ways: vec![], moved: None, priors: vec![], swapped: vec![],
    }));
    x
}

/// Сколько раз человеку сказано об обмене и последний текст.
pub async fn calls(core: &Core) -> (usize, String) {
    let log = core.inner.deps.journal.list(1000, None).await.unwrap();
    let all: Vec<_> = log.into_iter().filter(|r| r.kind == "core.usdt_swap" && r.message.contains(" ждёт — ")).map(|r| r.message).collect();
    (all.len(), all.first().cloned().unwrap_or_default())
}

pub fn ready() -> Swap {
    Swap::Ready { why: None }
}

pub fn mexc() -> Spot {
    Spot::from(&v("mexc"))
}

pub fn of(core: &Core, id: &str) -> Deal {
    core.deals().into_iter().find(|x| x.id == id).unwrap()
}

/// Часть сделки на mexc.
pub fn back(core: &Core, id: &str) -> UsdtReturn {
    part(&of(core, id), &mexc()).unwrap().clone()
}

/// Шаг обмена сделки.
pub fn step(core: &Core, id: &str) -> Swap {
    match back(core, id) {
        UsdtReturn::Converting { step, .. } => step,
        x => panic!("обмена нет: {x:?}"),
    }
}

/// Ждёт, пока `ready` не станет верным. Паника — не дождались.
pub async fn until(what: &str, core: &Core, ready: impl Fn() -> bool) {
    for _ in 0..1000 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("не дождались: {what}; {:?}", core.deals().iter().map(|x| (x.id.clone(), x.usdt_return.clone())).collect::<Vec<_>>());
}

/// Время, за которое биржу успеют спросить не раз.
pub async fn a_while() {
    tokio::time::sleep(Duration::from_millis(250)).await;
}
