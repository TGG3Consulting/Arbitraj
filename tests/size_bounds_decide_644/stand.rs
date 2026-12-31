//! Файл: tests/size_bounds_decide_644/stand.rs
//! Что делает: настоящее ядро с двумя площадками на записях CAKE (tests/size_common): биржа отвечает котировкой записанного
//! стакана, DEX — обменом в записанном пуле V2 (функция адаптера) и считает, сколько раз его спросили. Остального
//! контракта расчёт кандидата не зовёт — NotApplicable. Кто вызывает: tests/size_bounds_decide_644.rs.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use arb::core::Core;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::num::{to_decimal, to_units};
use arb::venues::bsc_dex::quote::pool_quote::swap;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::sieve_common::{cake, frozen};
use crate::size_common::{CAKE, Rec, USDT};

fn unused<T>() -> GatewayResult<T> {
    let text = "стенд: не используется";
    Err(GatewayError::new(ErrorCode::NotApplicable, None, text))
}

#[derive(Clone)]
pub struct Tape {
    pub kind: VenueKind,
    pub rec: Arc<Rec>,
    pub asked: Arc<AtomicU32>,
}

#[async_trait::async_trait]
impl Venue for Tape {
    fn id(&self) -> VenueId {
        VenueId(
            match self.kind {
                VenueKind::Cex => "bingx",
                VenueKind::Dex => "bsc_dex",
            }
            .into(),
        )
    }
    fn kind(&self) -> VenueKind {
        self.kind
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, _: &arb::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        if self.kind == VenueKind::Cex {
            return Ok(frozen(&self.rec, side).price(qty));
        }
        let sell = side == Side::Sell;
        let from = if sell { CAKE } else { USDT };
        let units = to_units(qty, 18).unwrap();
        let s = swap(&self.rec.ctx, &self.rec.pool, from, sell, units)?;
        let usdt = if sell { s.amount_out } else { s.amount_in };
        Ok(Quote {
            venue: self.id(),
            asset: cake(),
            side,
            qty,
            fillable_qty: qty,
            avg_price: to_decimal(usdt, 18).unwrap() / qty,
            costs: vec![],
            route: None,
            signal_route: None,
            pick: None,
            at: Utc::now(),
            cash: arb::core::types::Cash::Base,
            raw: None,
        })
    }
    async fn quote_snapshot(&self, _: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        match self.kind {
            VenueKind::Cex => Ok(Arc::new(frozen(&self.rec, side))),
            VenueKind::Dex => unused(),
        }
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> {
        unused()
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        unused()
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
    async fn subscribe_market(
        &self,
        _: Vec<arb::core::types::Pair>,
        _loaded: Vec<String>,
        _: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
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

pub async fn set(core: &Core, name: &str, venue: Option<&str>, v: Option<Value>) {
    let scope = venue.map_or(Scope::Global, |x| Scope::Venue(x.into()));
    let s = &core.inner.deps.settings;
    s.set(name, scope, v, "тест").await.unwrap();
}

/// Площадки, кошелёк строки биржи, стакан и настройки живого бота. Возвращает: счётчик котировок DEX.
pub async fn open(core: &Core, rec: Arc<Rec>) -> Arc<AtomicU32> {
    let venue = |kind| Tape {
        kind,
        rec: rec.clone(),
        asked: Default::default(),
    };
    let (cex, dex) = (venue(VenueKind::Cex), venue(VenueKind::Dex));
    let asked = dex.asked.clone();
    let i = &core.inner;
    *i.kinds.write().unwrap() = [&cex, &dex].map(|v| (v.id(), v.kind)).to_vec();
    for v in [cex, dex] {
        i.deps.gw.register(Arc::new(v)).await;
    }
    let book = frozen(&rec, Side::Buy).book;
    i.market.write().unwrap().apply(MarketEvent::Book(book));
    let a = i.deps.settings.accounts();
    let id = a.reserve_id().await.unwrap();
    let key = "wallet.test.key";
    a.add(&id, "тест", key, "bsc_dex", "тест").await.unwrap();
    let row = a.row_key("bingx", "bsc_dex").into_owned();
    a.map_set(&row, Some(&id), "тест").await.unwrap();
    for v in ["bingx", "bsc_dex"] {
        set(core, "venue.quote_asset", Some(v), Some(json!("USDT"))).await;
    }
    let slip = Some(json!("0.5"));
    set(core, "exec.dex_slippage_pct", Some("bsc_dex"), slip).await;
    for (name, v) in [
        ("money.min_profit_usd", json!("0.1")),
        ("money.min_profit_pct", json!("0.01")),
        ("money.max_per_trade_usd", json!("1000")),
        ("money.max_per_coin_usd", json!("1000")),
        ("money.max_in_transit_usd", json!("1000")),
        ("size.bisect_steps", json!(12)),
        ("size.bisect_probes", json!(3)),
        ("size.grid_points", json!(16)),
        ("size.refine_steps", json!(30)),
        ("size.tolerance_pct", json!("1")),
        ("size.max_evals", json!(300)),
    ] {
        set(core, name, None, Some(v)).await;
    }
    asked
}
