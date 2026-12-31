//! Файл: tests/multicur_twin_common/mod.rs
//! Что делает: проверка механизма, не запись — биржа с двумя парами одной монеты (основная валюта и USDC): у каждой пары своя
//! цена, свой учёт потока (настоящий gateway/feed_reg.rs) и свои ответы REST. Ответы составлены по контракту шлюза. Правило
//! свежести — как в контракте book_confirmed: кадр не старше STALE или подтверждение не истекло. Ядро — стенд tests/deod_661_common.
//! Кто вызывает: tests/multicur_keys_770.rs, tests/multicur_feed_770.rs, tests/multicur_settings_770.rs. От чего зависит: arb::gateway, arb::core.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::deep_book::{self, Deeper};
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::feed_health::{BookPrint, BookVersion, Cmd, FeedHealth};
use arb::gateway::feed_reg::{ConnHandle, FeedReg};
use arb::gateway::frozen::{BookFee, FrozenBook, QuoteSnapshot};
use arb::gateway::sell_band::SellBand;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::deod_661_common::{COIN, asset, d};

pub const ID: &str = "kucoin";
/// venue.book_stale_ms стенда.
pub const STALE: i64 = 1_000;

pub fn usdc() -> Cash {
    Cash::Named("USDC".into())
}

/// Пара монеты стенда.
pub fn pair(cash: &Cash) -> Pair {
    Pair::for_test(&asset(), cash.clone())
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Стакан пары: один уровень с каждой стороны.
pub fn book(cash: &Cash, price: &str) -> OrderBook {
    let row = |p: Decimal| vec![PriceLevel { price: p, qty: d("1000000") }];
    OrderBook {
        venue: VenueId(ID.into()),
        asset: asset(),
        bids: row(d(price)),
        asks: row(d(price) * d("1.001")),
        exchange_time: None,
        received_at: chrono::Utc::now(),
        cash: cash.clone(),
    }
}

#[derive(Default)]
pub struct State {
    pub feed: FeedReg,
    /// Валюта → цена пары.
    pub price: Mutex<HashMap<Cash, &'static str>>,
    /// Валюта → номер книги на бирже (ответ REST).
    pub ids: Mutex<HashMap<Cash, i64>>,
    /// Валюта → нижняя граница продажи.
    pub floor: Mutex<HashMap<Cash, &'static str>>,
    /// Подтверждения: валюта → срок; снятые — 0.
    pub until: Mutex<HashMap<Cash, i64>>,
    /// Адаптер не знает второй пары: на стакан из REST отвечает основной.
    pub only_base: AtomicBool,
    /// Отпечаток данных котировки (contract signal_epoch); None — не ведёт.
    pub epoch: Mutex<Option<String>>,
    /// Тикер → имена его сетей у биржи (справочник одной монеты).
    pub nets: Mutex<HashMap<&'static str, Vec<&'static str>>>,
    /// Что просило ядро: (что, валюта).
    pub calls: Mutex<Vec<(&'static str, Cash)>>,
}

#[derive(Clone, Default)]
pub struct Twin(pub Arc<State>);

/// Запись справочника сетей: монета и имя сети.
fn net(ticker: &str, network: &str) -> CoinNetworkInfo {
    CoinNetworkInfo {
        venue: VenueId(ID.into()),
        asset: Asset { chain: None, ticker: ticker.into(), contract: None },
        network: network.into(),
        deposit_enabled: true,
        withdraw_enabled: true,
        withdraw_fee: None,
        withdraw_fee_pct: None,
        use_net_withdrawal_budget: false,
        withdraw_min: None,
        withdraw_max: None,
        deposit_min: None,
        deposit_confirmations: None,
        withdraw_precision: None,
        withdraw_step: None,
        updated_at: chrono::Utc::now(),
    }
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Twin {
    /// Обе пары подписаны в одном соединении; сессия начата.
    pub fn connect(&self) -> (ConnHandle, mpsc::UnboundedReceiver<Cmd>) {
        let (ws, cmd) = self.0.feed.register("market-1", &[pair(&Cash::Base), pair(&usdc())]);
        ws.session_started();
        (ws, cmd)
    }

    pub fn set(&self, cash: &Cash, price: &'static str) {
        self.0.price.lock().unwrap().insert(cash.clone(), price);
    }

    fn note(&self, what: &'static str, on: &Pair) {
        self.0.calls.lock().unwrap().push((what, on.cash().clone()));
    }

    /// Сколько раз ядро просило `what` для пары.
    pub fn asked(&self, what: &str, cash: &Cash) -> usize {
        self.0.calls.lock().unwrap().iter().filter(|(w, c)| *w == what && c == cash).count()
    }

    fn frozen(&self, on: &Pair, side: Side) -> FrozenBook {
        let price = self.0.price.lock().unwrap()[on.cash()];
        let book = book(on.cash(), price);
        let fee = BookFee { rate: Decimal::ZERO, per_coin: false, asset: "USDT".into(), paid_in: None };
        FrozenBook { venue: self.id(), asset: on.asset().clone(), side, book, fee, taken_at: chrono::Utc::now() }
    }

    /// Стакан потока этой пары свежий: кадр или подтверждение (контракт book_confirmed).
    fn fresh(&self, on: &Pair) -> GatewayResult<()> {
        let h = self.0.feed.health_for(false, true, true, Some(("market-1", on)));
        let last = h.conns.iter().flat_map(|c| &c.pairs).filter_map(|p| p.last_ms).max().unwrap_or(0);
        let until = self.0.until.lock().unwrap().get(on.cash()).copied().unwrap_or(0);
        if now() - last <= STALE || now() <= until {
            return Ok(());
        }
        Err(GatewayError::new(ErrorCode::StaleData, Some(self.id()), "составлено: кадра пары нет"))
    }
}

#[async_trait::async_trait]
impl Venue for Twin {
    fn id(&self) -> VenueId {
        VenueId(ID.into())
    }
    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, on: &Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.fresh(on)?;
        self.note("quote", on);
        Ok(self.frozen(on, side).price(qty))
    }
    async fn quote_snapshot(&self, on: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.fresh(on)?;
        Ok(Arc::new(self.frozen(on, side)))
    }
    async fn quote_rest(&self, on: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.note("rest", on);
        Ok(Arc::new(self.frozen(on, side)))
    }
    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        let names = self.0.nets.lock().unwrap().get(ticker).cloned().unwrap_or_default();
        Ok(names.into_iter().map(|n| net(ticker, n)).collect())
    }
    fn deeper(&self, _: usize, _: bool) -> Deeper {
        Deeper::Ask(&[5000])
    }
    async fn quote_deep(&self, on: &Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        self.note("deep", on);
        let mut all = self.frozen(on, side);
        for row in &mut all.book.bids {
            row.qty *= Decimal::TEN;
        }
        Ok(deep_book::snapshot(all, chrono::Utc::now(), rows, rows))
    }
    fn signal_epoch(&self, _: &Pair) -> Option<String> {
        self.0.epoch.lock().unwrap().clone()
    }
    async fn sell_band(&self, on: &Pair) -> GatewayResult<Option<SellBand>> {
        let min = self.0.floor.lock().unwrap().get(on.cash()).map(|x| d(x));
        Ok(min.map(|x| SellBand { limit_min: Some(x), limit_below_best: None, market_min: None, market_below_best: None, note: String::new() }))
    }
    fn feed_health_for(&self, one: Option<(&str, &Pair)>) -> Option<FeedHealth> {
        Some(self.0.feed.health_for(false, true, true, one))
    }
    async fn book_version(&self, on: &Pair) -> GatewayResult<BookVersion> {
        self.note("version", on);
        Ok(BookVersion { id: self.0.ids.lock().unwrap().get(on.cash()).copied(), ..Default::default() })
    }
    fn book_confirmed(&self, on: &Pair, until_ms: i64) {
        self.note("confirm", on);
        self.0.until.lock().unwrap().insert(on.cash().clone(), until_ms);
    }
    fn book_unconfirmed(&self, on: &Pair) {
        self.note("unconfirm", on);
        self.0.until.lock().unwrap().insert(on.cash().clone(), 0);
    }
    fn book_from_rest(&self, on: &Pair, levels: &BookPrint, _: i64, recv_ms: i64) -> GatewayResult<OrderBook> {
        self.note("rest_book", on);
        let received_at = chrono::DateTime::from_timestamp_millis(recv_ms).unwrap();
        let cash = if self.0.only_base.load(Ordering::SeqCst) { &Cash::Base } else { on.cash() };
        Ok(OrderBook { bids: levels.bids.clone(), asks: levels.asks.clone(), received_at, ..book(cash, "1") })
    }
    async fn resubscribe_pair(&self, conn: &str, on: &Pair) -> GatewayResult<()> {
        self.note("resub", on);
        self.0.feed.command(self.id(), conn, Cmd::Resub(on.clone()))
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> {
        unused()
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        Ok(vec![Balance { venue: self.id(), asset: COIN.into(), free: Decimal::ZERO, locked: Decimal::ZERO }])
    }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> {
        unused()
    }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> {
        unused()
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        unused()
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        unused()
    }
    async fn subscribe_market(&self, _: Vec<Pair>, _: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        unused()
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        unused()
    }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> {
        unused()
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        unused()
    }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> {
        unused()
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        unused()
    }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        unused()
    }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> {
        unused()
    }
}
