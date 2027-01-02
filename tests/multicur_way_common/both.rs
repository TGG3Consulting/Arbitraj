//! Файл: tests/multicur_way_common/both.rs
//! Что делает: решение 770, П6.4 — биржа стенда, которая и меняет валюты (tests/multicur_swap_common Bank), и выводит их (tests/multicur_way_common Till). Деньги одни —
//! у Bank: вывод их уменьшает, пришедшее получателю — прибавляет.
//! Кто вызывает: tests/multicur_return_swap_770.rs. От чего зависит: tests/{multicur_swap,multicur_way}_common.
#![allow(dead_code)]

use std::sync::Arc;

use arb::core::Core;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use arb::gateway::order_proof::{OrderFound, OrderProof};
use arb::gateway::pending::PendingRef;
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::mpsc;

use super::multicur_way_common::{Till, Tills};
use crate::multicur_money_common::{d, two};
use crate::multicur_swap_common::{Bank, pairs, rules};
use crate::t533_common::{set, v};

struct Both {
    bank: Bank,
    till: Till,
    all: Tills,
    /// Процесс, которому биржа отвечает (State::process): после перезапуска прежнему — никогда.
    process: u32,
}

impl Both {
    /// Задачи прежнего процесса умерли вместе с ним: здесь они просто не получают ответа.
    async fn alive(&self) {
        if self.all.st().process != self.process {
            std::future::pending::<()>().await;
        }
    }
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

#[async_trait::async_trait]
#[rustfmt::skip]
impl Venue for Both {
    fn id(&self) -> VenueId { self.bank.id() }
    fn kind(&self) -> VenueKind { VenueKind::Cex }
    fn swap_account(&self) -> GatewayResult<String> { self.bank.swap_account() }
    fn order_proof(&self) -> Option<OrderProof> { self.bank.order_proof() }
    async fn quote_snapshot(&self, on: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> { self.bank.quote_snapshot(on, side).await }
    async fn quote_rest(&self, on: &Pair, side: Side) -> GatewayResult<QuoteSnapshot> { self.bank.quote_rest(on, side).await }
    fn silent_balance(&self) -> bool { self.bank.silent_balance() }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> { self.bank.balances().await }
    async fn prepare_order(&self, req: TradeRequest) -> GatewayResult<(TradeRequest, PendingRef)> { self.bank.prepare_order(req).await }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> { self.bank.trade(req).await }
    async fn find_order(&self, p: &PendingRef, at: chrono::DateTime<chrono::Utc>) -> GatewayResult<OrderFound> { self.bank.find_order(p, at).await }
    async fn resolve_trade(&self, req: TradeRequest, p: &PendingRef) -> GatewayResult<Option<TradeResult>> { self.bank.resolve_trade(req, p).await }
    fn withdraw_closed(&self) -> Option<WithdrawClosed> { self.till.closed() }
    fn withdraw_closed(&self) -> Option<WithdrawClosed> { self.till.closed() }
    async fn withdraw(&self, r: WithdrawRequest) -> GatewayResult<Transfer> {
        let (cur, sum) = (r.asset.ticker.clone(), r.amount);
        let t = self.till.withdraw(r).await?;
        *self.bank.st().free.entry(cur).or_default() -= sum;
        Ok(t)
    }
    async fn withdrawal_status(&self, n: &str) -> GatewayResult<Transfer> { self.alive().await; self.till.withdrawal_status(n).await }
    async fn deposit_status(&self, a: &Asset, tx: &str) -> GatewayResult<Transfer> {
        self.alive().await;
        let t = self.till.deposit_status(a, tx).await?;
        if self.till.first(tx) {
            if self.all.st().fund {
                *self.all.st().lying.entry((self.bank.id.into(), a.ticker.clone())).or_default() += t.amount;
            } else {
                *self.bank.st().free.entry(a.ticker.clone()).or_default() += t.amount;
            }
        }
        Ok(t)
    }
    async fn deposit_to_trading(&self, a: &Asset, amount: Decimal) -> GatewayResult<Option<String>> {
        {
            let mut s = self.all.st();
            if !s.fund { return Ok(None); }
            let row = s.lying.entry((self.bank.id.into(), a.ticker.clone())).or_default();
            assert!(*row >= amount, "на счёте зачисления {row}, а перекладывают {amount}");
            *row -= amount;
            s.moved += 1;
        }
        *self.bank.st().free.entry(a.ticker.clone()).or_default() += amount;
        Ok(Some(format!("{amount} {} — на торговый счёт", a.ticker)))
    }
    async fn deposit_address(&self, a: &Asset, net: &str) -> GatewayResult<String> { self.till.deposit_address(a, net).await }
    async fn quote(&self, _: &Pair, _: Side, _: Decimal) -> GatewayResult<Quote> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<Pair>, _: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}

/// Бот Ethereum, обе биржи меняют USDC ↔ USDT (0,9999 / 1,0001) и выводят обе валюты; возврат в каждой сделке, повторов нет.
/// Возвращает: ядро, банк MEXC, банк BingX, выводы.
pub async fn both(name: &str) -> (Core, Bank, Bank, Tills) {
    let (core, _) = two(name).await;
    set(&core, "usdt_return.mode", Scope::Global, json!("per_trade")).await;
    let tills = Tills::default();
    let mut banks = vec![];
    for id in ["mexc", "bingx"] {
        let bank = Bank::new(id);
        register(&core, &bank, &tills).await;
        for (key, x) in [("venue.book_stale_ms", json!(60_000)), ("venue.order_poll_ms", json!(20)), ("venue.rate_limit_pause_ms", json!(20)), ("venue.balance_events", json!(false)), ("venue.networks_stale_s", json!(3600))] {
            set(&core, key, Scope::Venue(id.into()), x).await;
        }
        pairs(&core, id, vec![rules("0.1", "5")]);
        banks.push(bank);
    }
    // Записанный справочник сетей «прочитан сейчас».
    for i in core.inner.networks.write().unwrap().values_mut().flat_map(|rows| Arc::make_mut(rows).iter_mut()) {
        i.updated_at = chrono::Utc::now();
    }
    let bingx = banks.pop().unwrap();
    (core, banks.pop().unwrap(), bingx, tills)
}

async fn register(core: &Core, bank: &Bank, tills: &Tills) {
    let process = tills.st().process;
    core.inner.deps.gw.register(Arc::new(Both { bank: bank.clone(), till: tills.till(bank.id, VenueKind::Cex), all: tills.clone(), process })).await;
}

/// Новый процесс на той же базе и с теми же биржами; прежний свои сделки больше не ведёт, и биржи ему не отвечают.
pub async fn restart(old: Core, banks: [&Bank; 2], tills: &Tills) -> Core {
    let core = process(&old, banks, tills).await;
    *core.inner.networks.write().unwrap() = old.inner.networks.read().unwrap().clone();
    *core.inner.cash_addr.write().unwrap() = old.inner.cash_addr.read().unwrap().clone();
    *core.inner.usdt_other.write().unwrap() = old.inner.usdt_other.read().unwrap().clone();
    core
}

/// То же, но справочников сетей и адресов валют у нового процесса ещё нет: биржи не ответили.
pub async fn process(old: &Core, banks: [&Bank; 2], tills: &Tills) -> Core {
    old.inner.deals.lock().unwrap().clear();
    tills.st().process += 1;
    for bank in banks {
        register(old, bank, tills).await;
    }
    let core = Core::start(old.inner.deps.clone()).await;
    *core.inner.kinds.write().unwrap() = old.inner.kinds.read().unwrap().clone();
    for id in ["mexc", "bingx"] {
        pairs(&core, id, vec![rules("0.1", "5")]);
    }
    core
}

/// Стакан пары обмена — в память ядра: по нему ищут маршрут.
pub fn book(core: &Core, id: &str) {
    let level = |p: &str| vec![PriceLevel { price: d(p), qty: d("1000000") }];
    let now = chrono::Utc::now();
    let asset = Asset { ticker: "USDC".into(), chain: None, contract: None };
    let book = OrderBook { venue: v(id), asset, bids: level("0.9999"), asks: level("1.0001"), exchange_time: None, received_at: now, cash: Cash::Base };
    core.inner.market.write().unwrap().apply(MarketEvent::Book(book));
}

/// Открыт ли вывод (`out`) или приём валюты на бирже — в справочнике сетей ядра, с толчком ждущим, как после пересборки.
pub fn network(core: &Core, id: &str, cur: &str, out: bool, open: bool) {
    {
        let mut all = core.inner.networks.write().unwrap();
        for i in all.get_mut(&v(id)).map(Arc::make_mut).unwrap().iter_mut().filter(|i| i.asset.ticker == cur) {
            if out { i.withdraw_enabled = open } else { i.deposit_enabled = open }
        }
    }
    core.inner.swaps.pairs();
}
