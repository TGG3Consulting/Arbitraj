//! Файл: tests/return_dex_681_common/mod.rs
//! Что делает: проверка механизма, не запись — стенд решения 681 для случая ATS: монеты лежат на кошельке DEX, сделка
//! возвращается на биржу MEXC, откуда приехала, а счёт биржи не чист (locked). Живое ядро — стенд tests/deod_661_common;
//! поверх его площадок (Road) — вывод, зачисление, баланс с locked и стоимость вывода. Цены и балансы задаёт тест, ответы
//! составлены по контракту шлюза.
//! Кто вызывает: tests/return_dex_681.rs. От чего зависит: arb::core, tests/deod_661_common.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arb::core::deal::Deal;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::mpsc;

use crate::deod_661_common::shop::{Bids, Shop, State};
use crate::deod_661_common::*;

const HASH: &str = "0x00000000000000000000000000000000000000000000000000000000000006a1";

/// Что происходит между кошельком DEX и биржей.
#[derive(Default)]
pub struct Way {
    /// locked на счёте биржи.
    pub locked: Mutex<Decimal>,
    /// Счёт биржи станет чистым, как только бот прочитает кошелёк DEX (это делает повторный выбор).
    pub clears: Mutex<bool>,
    /// Количества запрошенных выводов.
    pub sent: Mutex<Vec<Decimal>>,
    /// Сколько раз прочитан счёт биржи с последнего чтения кошелька DEX.
    pub reads: AtomicUsize,
    /// Стаканы (биржа, DEX) после зачисления.
    pub after: Mutex<Option<(Bids, Bids)>>,
}

/// Площадка стенда с переводом.
#[derive(Clone)]
pub struct Road {
    pub shop: Shop,
    peer: Shop,
    way: Arc<Way>,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Road {
    fn dex(&self) -> bool {
        self.shop.kind() == VenueKind::Dex
    }

    fn moved(&self, asset: &Asset, amount: Decimal, status: TransferStatus) -> Transfer {
        Transfer {
            venue: self.id(),
            asset: asset.clone(),
            network: "BEP20".into(),
            amount,
            status,
            venue_ref: HASH.into(),
            tx_hash: Some(HASH.into()),
            fee: None,
            updated_at: chrono::Utc::now(),
        }
    }
}

#[async_trait::async_trait]
impl Venue for Road {
    fn id(&self) -> VenueId {
        self.shop.id()
    }
    fn kind(&self) -> VenueKind {
        self.shop.kind()
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, a: &Asset, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.shop.quote(a, side, qty).await
    }
    async fn quote_snapshot(&self, a: &Asset, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.shop.quote_snapshot(a, side).await
    }
    async fn quote_rest(&self, a: &Asset, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.shop.quote_rest(a, side).await
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.shop.trade(req).await
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.shop.trade_market_sell(req).await
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        let mut all = self.shop.balances().await?;
        if self.dex() {
            self.way.reads.store(0, Ordering::SeqCst);
            if *self.way.clears.lock().unwrap() {
                *self.way.locked.lock().unwrap() = Decimal::ZERO;
            }
        } else {
            self.way.reads.fetch_add(1, Ordering::SeqCst);
            all[0].locked = *self.way.locked.lock().unwrap();
        }
        Ok(all)
    }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        self.way.sent.lock().unwrap().push(req.amount);
        *self.shop.0.coin.lock().unwrap() -= req.amount;
        Ok(self.moved(&req.asset, req.amount, TransferStatus::Sent))
    }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> {
        let q = *self.way.sent.lock().unwrap().last().unwrap();
        Ok(self.moved(&asset(), q, TransferStatus::Sent))
    }
    /// Адрес есть только у биржи: перегон на DEX срывается до запроса вывода.
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        if self.dex() { unused() } else { Ok("стенд".into()) }
    }
    async fn deposit_status(&self, a: &Asset, _: &str) -> GatewayResult<Transfer> {
        let q = *self.way.sent.lock().unwrap().last().unwrap();
        *self.shop.0.coin.lock().unwrap() = q;
        if let Some((here, dex)) = self.way.after.lock().unwrap().take() {
            *self.shop.0.bids.lock().unwrap() = here;
            *self.peer.0.bids.lock().unwrap() = dex;
        }
        Ok(self.moved(a, q, TransferStatus::Credited))
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        Ok(vec![])
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<Asset>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}

/// Стенд, счёт MEXC и путь между ним и кошельком DEX.
pub struct Home {
    pub s: Stand,
    pub mexc: Shop,
    pub way: Arc<Way>,
}

/// На DEX — `coin` монет; цены DEX и MEXC — одним уровнем; на MEXC locked = 1. Ожидание чистого счёта — секунда.
pub async fn home(name: &str, coin: &str, dex: &str, mexc: &str) -> Home {
    let s = stand(&format!("681-{name}"), level("0.0001", "1")).await;
    let shop = Shop(Arc::new(State {
        id: "mexc",
        kind: VenueKind::Cex,
        bids: Mutex::new(level(mexc, "1000000")),
        after_order: Default::default(),
        after_quote: Default::default(),
        replies: Default::default(),
        orders: Default::default(),
        quotes: Default::default(),
        coin: Default::default(),
        coin_after: Default::default(),
        withdrawals: Default::default(),
    }));
    *s.dex.0.bids.lock().unwrap() = level(dex, "1000000");
    *s.dex.0.coin.lock().unwrap() = d(coin);
    let way = Arc::new(Way { locked: Mutex::new(Decimal::ONE), ..Default::default() });
    for (shop, peer) in [(&shop, &s.dex), (&s.dex, &shop)] {
        let road = Road { shop: shop.clone(), peer: peer.clone(), way: way.clone() };
        s.core.inner.deps.gw.register(Arc::new(road)).await;
    }
    s.core.inner.kinds.write().unwrap().push((v("mexc"), VenueKind::Cex));
    for (key, val) in [("venue.quote_asset", json!("USDT")), ("venue.enabled", json!(true)), ("venue.book_stale_ms", json!(5000)),
        ("venue.networks_stale_s", json!(3600)), ("transfer.max_time_s", json!(1))] {
        s.set(key, Some("mexc"), val).await;
    }
    s.set("profit.sigma_window_min", None, json!(60)).await;
    s.set("profit.price_move_k", None, json!("1")).await;
    for (from, to) in [("bsc_dex", "mexc"), ("mexc", "bsc_dex")] {
        s.set("venue.status_poll_ms", Some(from), json!(10)).await;
        s.set("profit.transit_mode", Some(from), json!("manual")).await;
        s.set("profit.transit_manual_s", Some(from), json!(16)).await;
        calm(&s, from, to);
    }
    let ev = MarketEvent::SpotPairs { venue: v("mexc"), tickers: vec![COIN.into()], pairs: vec![pair(None)], loaded_at: chrono::Utc::now() };
    s.core.inner.market.write().unwrap().apply(ev);
    s.units_known();
    s.coins(true, &["mexc", "bsc_dex"]);
    let net = s.core.inner.coins.read().unwrap().live[0].presence[0].info.clone().unwrap();
    s.core.inner.networks.write().unwrap().insert(v("mexc"), Arc::new(vec![net]));
    Home { s, mexc: shop, way }
}

/// σ продажи на `to` монет с `from` — ряд цен составлен тестом, как Stand::sigma.
fn calm(s: &Stand, from: &str, to: &str) {
    let now = chrono::Utc::now();
    let mut vol = s.core.inner.vol.lock().unwrap();
    for i in 0..60 {
        let p = if i % 2 == 0 { d("0.0078") } else { d("0.0078234") };
        let t = now - chrono::Duration::seconds(600 - i * 10);
        vol.sample(&v(to), &asset(), Side::Sell, &v(from), p, t, Some(60));
    }
}

/// Сделка, купленная на MEXC и зачисленная на DEX: LEFT монет, вложено 265 (с затратами 283) — в минусе на обеих площадках.
pub fn arrived() -> Deal {
    let mut x = deal(REST, LEFT, "265");
    x.direction = Direction { asset: asset(), buy_on: v("mexc"), sell_on: v("bsc_dex") };
    x.at = v("bsc_dex");
    let leg = |venue: &str, status| Transfer {
        venue: v(venue),
        asset: asset(),
        network: "BEP20".into(),
        amount: d(LEFT),
        status,
        venue_ref: if venue == "mexc" { "681-w" } else { "" }.into(),
        tx_hash: Some("681-tx".into()),
        fee: None,
        updated_at: chrono::Utc::now(),
    };
    x.transfers = vec![leg("mexc", TransferStatus::Sent), leg("bsc_dex", TransferStatus::Credited)];
    x
}
