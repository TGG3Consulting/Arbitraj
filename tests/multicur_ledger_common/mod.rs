//! Файл: tests/multicur_ledger_common/mod.rs
//! Что делает: решение 770, П8.1 — стенд учёта: ядро бота одной сети (tests/multicur_net_common), биржи отвечают только ценой газовых и скидочных
//! монет, исполнения, переводы и транзакции СОСТАВЛЕНЫ — числа выдуманные. Показ сделки, итога дня, статистики монеты и журнала — без времени.
//! Кто вызывает: tests/multicur_ledger_single_770.rs, tests/multicur_ledger_770.rs.
//! От чего зависит: tests/{multicur_net,t533}_common, arb::core.
#![allow(dead_code)]

use std::sync::Arc;

use arb::core::Core;
use arb::core::deal::Deal;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::multicur_net_common::Bot;
use crate::t533_common::{set, v};

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Биржа, которая знает только цены в своей основной валюте.
struct Priced(&'static str);

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

fn price(ticker: &str) -> Option<Decimal> {
    Some(d(match ticker {
        "BNB" => "600",
        "ETH" => "3000",
        "GT" => "10",
        _ => return None,
    }))
}

#[async_trait::async_trait]
#[rustfmt::skip]
impl Venue for Priced {
    fn id(&self) -> VenueId { v(self.0) }
    fn kind(&self) -> VenueKind { VenueKind::Cex }
    async fn quote(&self, on: &Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        let Some(p) = price(&on.asset().ticker).filter(|_| on.cash().is_base()) else { return unused() };
        Ok(Quote { venue: self.id(), asset: on.asset().clone(), side, qty, fillable_qty: qty, avg_price: p, costs: vec![], route: None,
            signal_route: None, pick: None, at: chrono::Utc::now(), cash: Cash::Base, raw: None })
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> { unused() }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> { unused() }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> { unused() }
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

/// Ядро бота с ценами газа. Газовая монета каждой сети — своя.
pub async fn core(bot: &Bot, name: &str, new_base: bool) -> Core {
    let (core, _) = bot.core(name, new_base).await;
    for (dex, gas) in [("bsc_dex", "BNB"), ("ethereum_dex", "ETH"), ("base_dex", "ETH")] {
        set(&core, "dex.gas_ticker", Scope::Venue(dex.into()), json!(gas)).await;
        set(&core, "venue.quote_asset", Scope::Venue(dex.into()), json!(if dex == "bsc_dex" { bot.quote } else { bot.cash })).await;
    }
    for id in ["bingx", "mexc"] {
        core.inner.deps.gw.register(Arc::new(Priced(id))).await;
    }
    core
}

/// Монета сделок стенда.
pub fn coin(chain: Option<ChainId>) -> Asset {
    let contract = Some("0x00000000000000000000000000000000000077a0".parse().unwrap());
    Asset { ticker: "XCOIN".into(), chain, contract }
}

/// Исполнение: сколько, по чём, комиссии (монета, количество); `cash` — валюта пары.
pub fn fill(venue: &str, a: &Asset, cash: Cash, side: Side, qty: &str, avg: &str, fees: &[(&str, &str)]) -> TradeResult {
    TradeResult {
        request: TradeRequest {
            venue: v(venue),
            asset: a.clone(),
            side,
            qty: d(qty),
            worst_price: OwnPx::for_test(d(avg)),
            deal_id: "770".into(),
            route: None,
            exit_position: side == Side::Sell,
            remeasure: None,
            cash,
            client_id: None,
        },
        status: TradeStatus::Filled,
        filled_qty: d(qty),
        avg_price: d(avg),
        fees: fees.iter().map(|(t, x)| Fee { asset: (*t).into(), amount: d(x), usd: None, protocol: false }).collect(),
        venue_ref: format!("{venue}-{side:?}-{qty}"),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    }
}

/// То же обменом в сети: газ — комиссией, разрешение и чаевые — в факте транзакции.
pub fn swap(mut r: TradeResult, approve: &str, tip: &str) -> TradeResult {
    let n = |s: &str| Some(d(s)).filter(|x| !x.is_zero()).map_or(Value::Null, |x| json!(x));
    r.chain = Some(serde_json::from_value(json!({
        "hash": format!("0x{:064x}", 0x770u32 + r.venue_ref.len() as u32), "nonce": 7, "channels": ["public"], "method": "Single", "outcome": "Included",
        "block": 1000, "gas_used": 210000, "gas_bnb": r.fees[0].amount, "tip_bnb": n(tip), "approve_gas_bnb": n(approve),
    })).unwrap());
    r
}

/// Перевод монеты: ушло и дошло, комиссия вывода.
pub fn moved(from: &str, to: &str, a: &Asset, sent: &str, came: &str, fee: Option<(&str, &str)>) -> (Transfer, Transfer) {
    let one = |venue: &str, amount: &str, status, fee: Option<(&str, &str)>| Transfer {
        venue: v(venue),
        asset: a.clone(),
        network: "NET".into(),
        amount: d(amount),
        status,
        venue_ref: format!("{venue}-w"),
        tx_hash: Some(format!("0x{:064x}", 0x771)),
        fee: fee.map(|(t, x)| Cost::new(CostKind::WithdrawFee, d(x), t, false)),
        updated_at: chrono::Utc::now(),
    };
    (one(from, sent, TransferStatus::Sent, fee), one(to, came, TransferStatus::Credited, None))
}

/// Покупка в учёте сделки — как executor.rs.
pub async fn buy(core: &Core, deal: &mut Deal, r: TradeResult) {
    arb::core::fills::trade(core, deal, &r).await;
    arb::core::deal_gas::charge(core, deal, &r.request.venue, &mut arb::core::deal_gas::of_filled(&r)).await;
    deal.buy = Some(r);
}

/// Продажа — как sell.rs.
pub async fn sell(core: &Core, deal: &mut Deal, r: TradeResult) {
    arb::core::deal_gas::charge(core, deal, &r.request.venue, &mut arb::core::deal_gas::of_filled(&r)).await;
    arb::core::fills::trade(core, deal, &r).await;
    deal.sells.push(r);
}

/// Перевод — как executor.rs: цена покупки — для потерь.
pub async fn go(core: &Core, deal: &mut Deal, t: (Transfer, Transfer)) {
    let (price, to) = (deal.buy.as_ref().unwrap().avg_price, t.1.venue.clone());
    arb::core::fills::transfer(core, deal, &t.0, &t.1, &to, price).await;
}

/// Дни и время в тексте — на одно слово.
pub fn calm(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let day = |i: usize| i + 10 <= c.len() && (0..10).all(|k| if k == 4 || k == 7 { c[i + k] == '-' } else { c[i + k].is_ascii_digit() });
    let (mut out, mut i) = (String::new(), 0);
    while i < c.len() {
        if day(i) {
            out.push_str("ДЕНЬ");
            i += 10;
            while i < c.len() && (c[i].is_ascii_digit() || "T:.Z".contains(c[i])) {
                i += 1;
            }
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// Запись сделки как в базе, без времени.
pub fn shown(deal: &Deal) -> String {
    calm(&serde_json::to_string(deal).unwrap())
}

/// Итог дня: память и база.
pub async fn day(core: &Core) -> String {
    let now = serde_json::to_value(&core.inner.risk.lock().unwrap().day).unwrap();
    let db = core.inner.deps.db.ledger().read(|c| c.query_row("SELECT group_concat(body) FROM daily_result", [], |r| r.get::<_, Option<String>>(0))).await;
    calm(&format!("{now} | {}", db.unwrap().unwrap_or_default()))
}

/// Записи журнала учёта по порядку.
pub async fn journal(core: &Core) -> Vec<String> {
    let mut all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.sort_by_key(|e| e.id);
    let kinds = ["core.ledger", "core.deal_closed", "core.gas_stats"];
    all.into_iter().filter(|e| kinds.contains(&e.kind.as_str())).map(|e| calm(&format!("{:?} {} {}", e.level, e.kind, e.message))).collect()
}
