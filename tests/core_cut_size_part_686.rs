//! Файл: tests/core_cut_size_part_686.rs
//! Что проверяет: проверка механизма, составлено по документации — решение 686 вместе с отрезом хвоста (661): часть
//! продажи отклонена «уменьшите объём» → половина части; остаток части ядро продаёт следующим ордером. Стакан — запись BingX
//! DEOD 23.12.2026 (стенд tests/deod_661_common); биржа стенда отказывает ордеру больше LIMIT монет, отказ — как у
//! Poloniex; деление — настоящая venues/cut_sell.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::core, arb::venues::cut_sell, tests/deod_661_common.
mod deod_661_common;

use std::sync::Arc;

use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use arb::settings::store::Store;
use arb::storage::journal::Journal;
use arb::venues::{cut_sell, poloniex};
use deod_661_common::shop::Shop;
use deod_661_common::*;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

/// Больше этого биржа стенда в одном ордере не берёт.
const LIMIT: &str = "50000";

/// Площадка стенда с отказом «уменьшите объём» под настоящей обёрткой.
#[derive(Clone)]
struct Desk {
    shop: Shop,
    settings: Store,
    journal: Journal,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Desk {
    async fn order(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        if req.qty > d(LIMIT) {
            self.shop.0.orders.lock().unwrap().push((req, false));
            let raw = r#"{"code":21356,"message":"Reduce order size."}"#;
            let op = poloniex::errors::Op::Trade;
            return Err(poloniex::errors::from_code(400, "21356", "Reduce order size.", op, raw));
        }
        self.shop.order(req, false)
    }
}

#[async_trait::async_trait]
impl Venue for Desk {
    fn id(&self) -> VenueId { self.shop.id() }
    fn kind(&self) -> VenueKind { self.shop.kind() }
    async fn quote(&self, a: &arb::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> { self.shop.quote(a, side, qty).await }
    async fn quote_snapshot(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> { self.shop.quote_snapshot(a, side).await }
    async fn quote_rest(&self, a: &arb::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> { self.shop.quote_rest(a, side).await }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        let cut = cut_sell::Cut {
            settings: &self.settings,
            journal: &self.journal,
            venue: "bingx",
            post: "POST /orders",
            asks: poloniex::errors::cut_size,
            spent: &std::sync::atomic::AtomicU64::new(0),
        };
        cut_sell::trade(cut, req, |_| Some(d("0.01")), |r| self.order(r)).await
    }
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> { self.shop.order(req, true) }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> { self.shop.balances().await }
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> { self.shop.withdraw(req).await }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> { unused() }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}

/// Годный верх 82 216,39 отклонён, половина 41 108,19 продана, остаток верха — следующим ордером по той же нижней цене;
/// хвост оценивается отдельно, учёт сходится с исполненным.
#[test]
fn a_part_above_the_junk_is_cut_and_finished() {
    big(async {
        let s = stand("686-part", frame(N67)).await;
        s.units_known();
        let i = &s.core.inner.deps;
        let desk = Desk { shop: s.bingx.clone(), settings: i.settings.clone(), journal: i.journal.clone() };
        i.gw.register(Arc::new(desk)).await;
        arb::core::manual_relay::run(&s.core, deal("686-PART", Q, "960")).await;
        let (t, all) = (s.lines("686-PART"), s.orders());
        println!("{t:#?}\n{all:?}");
        let first: Vec<_> = all.iter().take(3).map(|o| (o.0, o.1)).collect();
        let want = [(false, d("82216.39")), (false, d("41108.19")), (false, d("41108.20"))];
        assert_eq!(first, want, "{t:#?}");
        assert!(all.iter().take(3).all(|o| o.2 == d("0.0122")), "годный верх — не дешевле 0,0122: {all:?}");
        let x = s.saved("686-PART");
        let sold: Vec<_> = x.sells.iter().map(|r| r.filled_qty).collect();
        assert_eq!(sold[..2], [d("41108.19"), d("41108.20")], "{t:#?}");
        // Хвост в деление не попал: для него выбран перегон. Перевода у стенда нет — дальше прежнее правило кнопки
        // «перегон не состоялся — продажа здесь» (661), одним ордером.
        assert!(t.iter().any(|l| l.contains("выбор — перегон на bsc_dex")), "{t:#?}");
        assert_eq!(all[3..].iter().map(|o| (o.0, o.1)).collect::<Vec<_>>(), [(false, d("31345.47"))], "{t:#?}");
        assert_eq!(sold.iter().sum::<Decimal>() + x.qty + x.dust, d(Q), "учёт сходится: {t:#?}");
    });
}
