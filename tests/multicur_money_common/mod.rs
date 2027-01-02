//! Файл: tests/multicur_money_common/mod.rs
//! Что делает: решение 770, П5.1 — стенд денег биржи: ядро бота одной сети (tests/multicur_net_common), биржи и DEX отвечают заданными остатками
//! и считают запросы. Сделки с возвратами в каждом состоянии СОСТАВЛЕНЫ — числа выдуманные.
//! Кто вызывает: tests/multicur_money_single_770.rs, tests/multicur_money_770.rs, tests/multicur_events_770.rs.
//! От чего зависит: tests/{multicur_net,t533}_common, arb::core.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arb::core::Core;
use arb::core::cash_accepted::Accepted;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::DealCash;
use arb::core::deal_group::DealGroup;
use arb::core::proceeds_ledger::CashPart;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::{Notify, mpsc};

use crate::multicur_net_common::Bot;
use crate::t533_common::{set, v};

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Остатки площадок стенда: (площадка, тикер) → свободно; счётчик запросов.
#[derive(Clone, Default)]
pub struct Purse {
    free: Arc<Mutex<HashMap<(String, String), Decimal>>>,
    asked: Arc<AtomicUsize>,
    /// Котировки: сколько спросили, держать ли ответ, толчок «отпустить».
    quotes: Arc<(AtomicUsize, AtomicBool, Notify)>,
}

impl Purse {
    pub fn put(&self, venue: &str, ticker: &str, free: &str) {
        self.free.lock().unwrap().insert((venue.into(), ticker.into()), d(free));
    }

    /// Держать ответы котировок (true) или отпустить (false).
    pub fn hold_quotes(&self, on: bool) {
        self.quotes.1.store(on, Ordering::SeqCst);
        self.quotes.2.notify_waiters();
    }

    /// Сколько котировок спросили.
    pub fn quoted(&self) -> usize {
        self.quotes.0.load(Ordering::SeqCst)
    }

    /// Сколько раз спросили остатки; счётчик — с нуля.
    pub fn asked(&self) -> usize {
        self.asked.swap(0, Ordering::SeqCst)
    }
}

struct Place {
    id: &'static str,
    kind: VenueKind,
    purse: Purse,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

#[async_trait::async_trait]
#[rustfmt::skip]
impl Venue for Place {
    fn id(&self) -> VenueId { v(self.id) }
    fn kind(&self) -> VenueKind { self.kind }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(Place { id: self.id, kind: self.kind, purse: self.purse.clone() }))
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.purse.asked.fetch_add(1, Ordering::SeqCst);
        // Ответ биржи приходит не сразу: пока его ждут, спросить могут и другие.
        tokio::task::yield_now().await;
        let all = self.purse.free.lock().unwrap();
        let mut rows: Vec<Balance> = all.iter().filter(|((p, _), _)| p == self.id)
            .map(|((_, t), free)| Balance { venue: self.id(), asset: t.clone(), free: *free, locked: Decimal::ZERO }).collect();
        rows.sort_by(|a, b| a.asset.cmp(&b.asset));
        Ok(rows)
    }
    async fn quote(&self, _: &Pair, _: Side, _: Decimal) -> GatewayResult<Quote> {
        let open = self.purse.quotes.2.notified();
        self.purse.quotes.0.fetch_add(1, Ordering::SeqCst);
        if self.purse.quotes.1.load(Ordering::SeqCst) { open.await; }
        unused()
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> { unused() }
    async fn transfer_lookup(&self, _: &arb::gateway::fund_lookup::TransferQuery) -> GatewayResult<arb::gateway::fund_lookup::Found> {
        Ok(arb::gateway::fund_lookup::Found::Done { op_id: "op1".into() })
    }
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

/// Ядро бота с остатками стенда у обеих бирж и площадок DEX.
pub async fn core(bot: &Bot, name: &str, new_base: bool) -> (Core, Purse) {
    let (core, _) = bot.core(name, new_base).await;
    let purse = Purse::default();
    for id in ["bsc_dex", "ethereum_dex", "base_dex"] {
        let quote = if id == "bsc_dex" { bot.quote } else { bot.cash };
        set(&core, "venue.quote_asset", Scope::Venue(id.into()), json!(quote)).await;
    }
    for (id, kind) in [("bingx", VenueKind::Cex), ("mexc", VenueKind::Cex), ("bsc_dex", VenueKind::Dex), ("ethereum_dex", VenueKind::Dex), ("base_dex", VenueKind::Dex)] {
        core.inner.deps.gw.register(Arc::new(Place { id, kind, purse: purse.clone() })).await;
    }
    (core, purse)
}

/// Бот Ethereum (валюта сети USDT), обе биржи — со списком USDT, USDC; K(USDC) = 0,5 — число человека; адрес USDC — из записанных ответов бирж.
pub async fn two(name: &str) -> (Core, Purse) {
    let bot = crate::multicur_net_common::ETHEREUM;
    let (core, purse) = core(&bot, name, true).await;
    for id in ["bingx", "mexc"] {
        let at = || Scope::Venue(id.into());
        set(&core, "venue.quote_list", at(), json!(["USDT", "USDC"])).await;
        set(&core, "venue.quote_k_manual", at(), json!(true)).await;
        set(&core, "venue.quote_k", at(), json!(["USDC 0.5"])).await;
    }
    arb::core::cash_rate_job::start(&core).await;
    for _ in 0..500 {
        if core.inner.cash_rates.all().len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(arb::core::cash_rate::unit(&core, "USDT", false).is_some(), "список валют виден ядру");
    let chain = Some(bot.chain());
    let quote = [(v("bingx"), "USDC".to_string().into()), (v("mexc"), "USDC".to_string().into())].into();
    let addr = arb::core::registry_build::usdt_address_in(&core.inner.networks.read().unwrap(), &quote, chain.as_ref(), "USDC").unwrap();
    core.inner.cash_addr.write().unwrap().insert((chain, "USDC".into()), addr);
    (core, purse)
}

/// USDC сети бота стенда two.
pub fn usdc(core: &Core) -> Asset {
    let chain = Some(crate::multicur_net_common::ETHEREUM.chain());
    let contract = core.inner.cash_addr.read().unwrap().get(&(chain.clone(), "USDC".to_string())).copied();
    Asset { chain, ticker: "USDC".into(), contract }
}

/// Монета сделок стенда.
pub fn coin(chain: Option<ChainId>) -> Asset {
    Asset { ticker: "XCOIN".into(), chain, contract: Some("0x00000000000000000000000000000000000077a0".parse().unwrap()) }
}

pub fn way(chain: Option<ChainId>, from: &str, to: &str) -> Direction {
    Direction { asset: coin(chain), buy_on: v(from), sell_on: v(to), buy_cash: Cash::Base, sell_cash: Cash::Base }
}

/// Закрытая сделка с частями возврата, кошелёк `w`.
pub fn deal(id: &str, dir: Direction, parts: Vec<UsdtReturn>) -> Deal {
    let mut x = Deal::new(id.into(), dir, json!({}), Decimal::ZERO);
    x.dex_account = Some(DexAccountId("w".into()));
    x.step = Step::Closed;
    let mut parts = parts.into_iter();
    x.usdt_return = parts.next();
    x.usdt_return_parts = parts.collect();
    x
}

pub fn pending(from: &str, to: &str, amount: &str, cur: Option<&str>) -> UsdtReturn {
    UsdtReturn::Pending { amount: d(amount), from: v(from), to: v(to), cur: cur.map(Into::into), no: None, unasked: false }
}

pub fn retrying(from: &str, to: &str, amount: &str, cur: Option<&str>) -> UsdtReturn {
    UsdtReturn::Retrying { amount: d(amount), from: v(from), to: v(to), tries: 1, why: "составлено".into(), cur: cur.map(Into::into), no: None }
}

pub fn lost(at: &str, amount: &str, cur: Option<&str>) -> UsdtReturn {
    UsdtReturn::NotReturned { result_at_failure: None, amount: d(amount), at: v(at), why: "составлено".into(), maybe_sent: None, cur: cur.map(Into::into), no: None }
}

pub fn done(from: &str, to: &str, amount: &str) -> UsdtReturn {
    UsdtReturn::Done { amount: d(amount), credited: d(amount), from: v(from), to: v(to), sent: None, fee_usd: None, cur: None, no: None, cost: None, swaps: vec![], rest: None }
}

/// Площадка приняла вывод части.
pub fn accepted(id: &str, from: &str, qty: &str, part: &str) -> Accepted {
    Accepted { relay: format!("{id}u"), from: v(from), qty: d(qty), part: d(part), clue: Default::default(), checking: false, cur: None, no: None }
}

/// Выручка сделки ждёт общего возврата группы.
pub fn group(id: &str, from: &str, amount: &str, cur: Option<&str>) -> Box<DealGroup> {
    let mut g = DealGroup::new(id);
    g.wait = Some((v(from), d(amount)));
    g.cur = cur.map(Into::into);
    Box::new(g)
}

/// Продана на `at` за `sums` (валюта, сумма), остановлена до K.
pub fn waits_k(id: &str, dir: Direction, at: &str, sums: &[(&str, &str)]) -> Deal {
    let mut x = deal(id, dir, vec![]);
    x.step = Step::Halted;
    x.cash = Some(Box::new(DealCash {
        unit: "USDT".into(),
        buy: "USDT".into(),
        k: vec![],
        main: vec![],
        sell: "USDC".into(),
        dex_out: None,
        back: None,
        goes: None,
        unpriced: Decimal::ZERO,
        closing: Some("продано".into()), steps: vec![], ways: vec![], moved: None, priors: vec![], swapped: vec![],
    }));
    let part = |(cur, sum): &(&str, &str)| CashPart { venue: v(at), quote: (*cur).into(), raw: d(sum), ledger: Decimal::ZERO, unpriced: d(sum), gone: Decimal::ZERO };
    x.cash_parts = sums.iter().map(part).collect();
    x
}

/// Сделки сохранены — в памяти и базе.
pub async fn keep(core: &Core, all: &[Deal]) {
    for x in all {
        arb::core::ledger::save(core, x).await;
    }
}
