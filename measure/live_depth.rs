//! Замер решения 671 (временная ветка): первая продажа и обычные повторы — один и тот же файл в живой сборке и в новой.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::mpsc;

use super::deal::{Deal, Step};
use super::dexdex_flash_tests::{core, dos};
use super::engine::{Core, lk, wr};
use super::sell::BUTTON;
use super::sell_loop::Job;
use super::stuck_reason::StuckReason;
use super::{ledger, manual_relay, sell, stack_depth, stuck};
use crate::core::types::*;
use crate::gateway::contract::*;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::settings::scope::Scope;

#[derive(Default)]
struct Script {
    price: Decimal,
    coin: Decimal,
    depth: Option<Decimal>,
    refuse: u32,
    halted: u32,
    trades: u32,
}

#[derive(Clone, Default)]
struct Dex(Arc<Mutex<Script>>);

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

#[async_trait::async_trait]
impl Venue for Dex {
    fn id(&self) -> VenueId {
        VenueId("eth_dex".into())
    }
    fn kind(&self) -> VenueKind {
        VenueKind::Dex
    }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(self.clone()))
    }
    async fn quote(&self, a: &Asset, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        stack_depth::spot("котировка");
        let (avg_price, depth) = {
            let s = self.0.lock().unwrap();
            (s.price, s.depth)
        };
        Ok(Quote {
            venue: self.id(),
            asset: a.clone(),
            side,
            qty,
            fillable_qty: depth.map_or(qty, |d| d.min(qty)),
            avg_price,
            costs: Vec::new(),
            route: None,
            signal_route: None,
            pick: None,
            at: chrono::Utc::now(),
        })
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        stack_depth::spot("ордер");
        let (refuse, halted) = {
            let mut s = self.0.lock().unwrap();
            s.trades += 1;
            let refuse = s.refuse > 0;
            let halted = !refuse && s.halted > 0;
            (s.refuse, s.halted) = (s.refuse.saturating_sub(1), s.halted - u32::from(halted));
            (refuse, halted)
        };
        if refuse {
            return Err(GatewayError::new(ErrorCode::SwapReverted, Some(self.id()), "проба продажи откатилась"));
        }
        if halted {
            return Err(GatewayError::new(ErrorCode::QueueHalted, Some(self.id()), "очередь остановлена"));
        }
        Ok(TradeResult {
            status: TradeStatus::Filled,
            filled_qty: req.qty,
            avg_price: self.0.lock().unwrap().price,
            request: req,
            fees: Vec::new(),
            venue_ref: "0x670".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
        })
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        unused()
    }
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        stack_depth::spot("баланс");
        let free = self.0.lock().unwrap().coin;
        Ok(Some(Balance { venue: self.id(), asset: asset.into(), free, locked: Decimal::ZERO }))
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
    async fn subscribe_market(&self, _: Vec<Asset>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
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

fn eth() -> VenueId {
    VenueId("eth_dex".into())
}

fn selling(id: &str) -> Deal {
    let mut d = dos();
    (d.id, d.at, d.step) = (id.into(), eth(), Step::Selling);
    d.direction.sell_on = eth();
    d.dex_account = Some(DexAccountId("w1".into()));
    (d.qty, d.proceeds) = (Decimal::from(1_000), Decimal::ZERO);
    (d.usdt_return, d.group) = (None, None);
    d.sells.clear();
    d
}

#[derive(Clone, Copy, Debug)]
enum How {
    Entry,
    AfterRelay,
    Button,
    Relay,
    Mode,
    PressSell,
    PressRelay,
}

async fn stand(tag: String, mode: &'static str) -> (Core, Dex) {
    let core = core(&tag).await;
    let dex = Dex::default();
    {
        let mut s = dex.0.lock().unwrap();
        (s.price, s.coin) = (Decimal::ONE, Decimal::from(3_000));
    }
    core.inner.deps.gw.register(Arc::new(dex.clone())).await;
    let kinds = [(eth(), VenueKind::Dex), (VenueId("mexc".into()), VenueKind::Cex)];
    *wr(&core.inner.kinds) = kinds.into_iter().collect();
    let venue = || Scope::Venue("eth_dex".into());
    for (name, at, v) in [
        ("venue.quote_asset", venue(), json!("USDT")),
        ("exec.dex_slippage_pct", venue(), json!("0.5")),
        ("send.queue_max_wait_s", venue(), json!(5)),
        ("stuck.mode", Scope::Global, json!(mode)),
        ("stuck.wait_ms", Scope::Global, json!(200)),
        ("stuck.max_loss_pct", Scope::Global, json!("100")),
        ("stuck.max_relays", Scope::Global, json!(2)),
        ("stuck.relay_max_loss_pct", Scope::Global, json!("100")),
        ("stuck.unsent_retries_max", Scope::Global, json!(3)),
        ("usdt_return.mode", Scope::Global, json!("per_trade")),
    ] {
        if let Err(e) = core.inner.deps.settings.set(name, at, Some(v), "замер").await {
            println!("НАСТРОЙКА|{name}|{e}");
        }
    }
    (core, dex)
}

#[inline(never)]
fn job(core: &Core, how: How, d: Deal) -> Job {
    let c = core.clone();
    match how {
        How::Entry => Box::pin(async move { sell::sell_or_stuck(&c, d).await }),
        How::AfterRelay => Box::pin(async move { sell::sell_after_relay(&c, d).await }),
        How::Button => Box::pin(async move { sell::market(&c, d, BUTTON).await }),
        How::Relay => Box::pin(async move { manual_relay::run(&c, d).await }),
        How::Mode => Box::pin(async move { stuck::handle(&c, d, StuckReason::Unprofitable).await }),
        How::PressSell | How::PressRelay => Box::pin(async move {
            let deal_id = d.id.clone();
            let action = match how {
                How::PressSell => ManualAction::SellHalted { deal_id },
                _ => ManualAction::SellHaltedReturn { deal_id },
            };
            let cmd = ManualCommand { action, source: CommandSource::Ui, by: None, at: chrono::Utc::now() };
            if let Err(e) = c.command(cmd).await {
                println!("КНОПКА|{how:?}|{e}");
                return;
            }
            for _ in 0..1_000 {
                let step = lk(&c.inner.deals).get(&d.id).map(|d| d.step);
                if matches!(step, Some(Step::Closed | Step::Halted | Step::WaitingHuman)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }),
    }
}

fn go(name: &'static str, how: How, mode: &'static str, tweak: fn(&mut Script)) {
    let build = || tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_stack_size(16 << 20).enable_all().build().unwrap();
    let rt = build();
    let id = format!("д671-{name}");
    let mut d = selling(&id);
    if matches!(how, How::PressSell | How::PressRelay) {
        d.step = Step::Halted;
    }
    let tag = format!("depth-{name}");
    let (core, dex) = rt.block_on(rt.spawn(stand(tag, mode))).unwrap();
    tweak(&mut dex.0.lock().unwrap());
    let (c, x) = (core.clone(), d.clone());
    rt.block_on(rt.spawn(async move { ledger::save(&c, &x).await })).unwrap();
    let c = core.clone();
    let (depth, spots) = stack_depth::measure(move || async move {
        let _ = tokio::time::timeout(Duration::from_secs(40), job(&c, how, d)).await;
    });
    let d = lk(&core.inner.deals).get(&id).cloned().unwrap();
    let last = d.timeline.last().map(|(_, t)| t.chars().take(110).collect::<String>()).unwrap_or_default();
    println!(
        "ГЛУБИНА|{name}|{depth}|{spots:?}|шаг {:?}, продаж {}, ордеров {}, осталось {}|{last}",
        d.step,
        d.sells.len(),
        dex.0.lock().unwrap().trades,
        d.qty
    );
}

macro_rules! cases {
    ($($f:ident: $name:literal, $how:ident, $mode:literal, $tweak:expr;)*) => {$(
        #[test]
        fn $f() {
            go($name, How::$how, $mode, $tweak);
        }
    )*};
}

fn part(s: &mut Script) {
    s.depth = Some(Decimal::from(400));
}
fn cheap(s: &mut Script) {
    s.price = Decimal::new(1, 3);
}

cases! {
    a01: "первая продажа", Entry, "wait", |_| {};
    a02: "первая продажа, отказ до отправки", Entry, "loss_limit", |s| s.refuse = 2;
    a03: "первая продажа, очередь стоит", Entry, "loss_limit", |s| s.halted = 2;
    a04: "первая продажа, невыгодно, ожидание", Entry, "wait", cheap;
    a05: "первая продажа, невыгодно, порог", Entry, "loss_limit", cheap;
    a06: "первая продажа, невыгодно, перегон", Entry, "relay", cheap;
    a07: "после перегона", AfterRelay, "wait", |_| {};
    b01: "режим, порог", Mode, "loss_limit", cheap;
    b02: "режим, ожидание", Mode, "wait", cheap;
    b03: "режим, перегон", Mode, "relay", |_| {};
    b04: "режим, перегон, отказ", Mode, "relay", |s| s.refuse = 2;
    c01: "продать", Button, "wait", |_| {};
    c02: "продать, отказ до отправки", Button, "wait", |s| s.refuse = 2;
    c03: "продать, очередь стоит", Button, "wait", |s| s.halted = 2;
    c04: "продать и перегнать", Relay, "wait", |_| {};
    c05: "продать и перегнать, часть", Relay, "wait", part;
    c06: "продать и перегнать, часть, отказ", Relay, "wait", |s| { part(s); s.refuse = 2; };
    d01: "кнопка «Продать»", PressSell, "wait", |_| {};
    d02: "кнопка «Продать и перегнать»", PressRelay, "wait", |_| {};
    d03: "кнопка «Продать и перегнать», часть", PressRelay, "wait", part;
    d04: "кнопка «Продать», отказ до отправки", PressSell, "wait", |s| s.refuse = 2;
}
