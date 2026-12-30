//! Release regressions use the deployed 2 MiB Tokio stack. Debug tests exercise the same refusal paths.
//! Public callbacks must propagate local refusals before sending anything.

use super::{BscDex, ctx::Place, settings_epoch};
use crate::core::types::{Asset, Cash, ChainId, DexRoute, RouteMode, Side, TradeRequest};
use crate::gateway::{contract::Venue, errors::ErrorCode};
use crate::settings::scope::Scope;
use rust_decimal::Decimal;
use serde::Deserialize;

#[derive(Deserialize)]
struct RecordedTrade {
    route: DexRoute,
    asset: Asset,
    qty: Decimal,
    deal_id: String,
}

enum Callback {
    Trade,
}

#[cfg(not(debug_assertions))]
const RELEASE_WORKER: usize = 2 * 1024 * 1024;

#[cfg(not(debug_assertions))]
#[test]
fn trade_on_default_worker_stack_rejects_missing_wallet() {
    check_callback(Callback::Trade, RELEASE_WORKER);
}

#[cfg(not(debug_assertions))]
#[test]
fn recorded_real_bsc_sale_on_default_worker_stack() {
    check_real_sale(RELEASE_WORKER, Cash::Base);
}

/// Решение 770: та же продажа за валюту возврата R. Глубина всего пути, R против D, — числом в tests/multicur_sell_for_770.rs.
#[cfg(not(debug_assertions))]
#[test]
fn recorded_sale_for_another_cash_on_default_worker_stack() {
    check_real_sale(RELEASE_WORKER, another_cash());
}

// Unoptimized callback construction needs more stack than the shipped release.
// The Linux release workflow runs both callbacks with the deployed stack size.
#[cfg(debug_assertions)]
#[test]
fn unoptimized_trade_and_sale_propagate_local_refusals() {
    let debug_worker = 16 * 1024 * 1024;
    check_callback(Callback::Trade, debug_worker);
    check_real_sale(debug_worker, Cash::Base);
    check_real_sale(debug_worker, another_cash());
}

/// R сцены — USDC сети BSC.
fn another_cash() -> Cash {
    let usdc = "0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d";
    Cash::Token(Box::new(("USDC".into(), usdc.parse().unwrap())))
}

fn runtime(worker: &'static str, stack_size: usize) -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .thread_name(worker)
        .thread_stack_size(stack_size)
        .build()
        .unwrap()
}

fn check_callback(callback: Callback, stack_size: usize) {
    let worker = match callback {
        Callback::Trade => "trade-stack-test",
    };
    runtime(worker, stack_size).block_on(async {
        let trade: RecordedTrade = serde_json::from_str(include_str!(
            "../../../tests/data/base_virtual_settlement_2026-12-03.json"
        ))
        .unwrap();
        let mut ctx = settings_epoch::tests::ctx("virtual-stack").await;
        ctx.place = Place {
            id: "base_dex",
            all: &["bsc_dex", "base_dex"],
        };
        let usdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        let quote = Asset {
            chain: Some(ChainId("base".into())),
            ticker: "USDC".into(),
            contract: Some(usdc.parse().unwrap()),
        };
        for (key, value) in [
            ("venue.quote_asset", "USDC"),
            ("dex.chain", "base"),
            ("dex.settlement_contract", usdc),
        ] {
            ctx.settings
                .set(
                    key,
                    Scope::Venue("base_dex".into()),
                    Some(serde_json::json!(value)),
                    "stack regression",
                )
                .await
                .unwrap();
        }
        let req = TradeRequest {
            deal_id: trade.deal_id,
            venue: ctx.venue(),
            asset: trade.asset.clone(),
            side: Side::Buy,
            qty: trade.qty,
            // This local refusal happens before the price limit is used.
            worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
            route: Some(trade.route),
            exit_position: false,
            remeasure: None,
            cash: crate::core::types::Cash::Base,
            client_id: None,
        };
        let dex = BscDex::new(ctx);
        dex.p.tokens.set(&[quote, trade.asset]);
        let adapter: Box<dyn Venue> = Box::new(dex);
        tokio::spawn(async move {
            assert_eq!(std::thread::current().name(), Some(worker));
            let venue = std::hint::black_box(adapter.as_ref());
            let (result, expected) = match callback {
                Callback::Trade => (venue.trade(req).await, "Кошелёк DEX не выбран"),
            };
            let error = result.expect_err("expected a local refusal");
            assert_eq!(error.code, ErrorCode::NotConfigured);
            assert!(error.message.contains(expected), "{}", error.message);
        })
        .await
        .unwrap();
    });
}

/// Exercise the public BSC Sell callback with the recorded quantity and quote.
/// The window lists pools but does not record a post-credit order or its leg allocations.
/// The injected event-feed lag stops the own-executor path before route verification or RPC.
fn check_real_sale(stack_size: usize, cash: Cash) {
    #[derive(Deserialize)]
    struct RealQuote {
        deal_id: String,
        asset: Asset,
        account: String,
        qty: Decimal,
        price: Decimal,
    }
    const WORKER: &str = "real-sell-stack-test";
    runtime(WORKER, stack_size).block_on(async {
        let recorded: RealQuote = serde_json::from_str(include_str!(
            "../../../tests/data/bsc_real_sell_2026-12-03.json"
        ))
        .unwrap();
        let ctx = settings_epoch::tests::ctx("real-sell-stack").await.with_account(&recorded.account);
        let usdt = "0x55d398326f99059ff775485246999027b3197955";
        for (key, value) in [
            ("venue.quote_asset", serde_json::json!("USDT")),
            ("dex.chain", serde_json::json!("bsc")),
            ("dex.settlement_contract", serde_json::json!(usdt)),
            ("dex.intermediate_enabled", serde_json::json!(true)),
        ] {
            let scope = Scope::Venue("bsc_dex".into());
            ctx.settings.set(key, scope, Some(value), "stack regression").await.unwrap();
        }
        let route = || DexRoute {
            mode: RouteMode::Direct,
            legs: Vec::new(),
            block: 1,
            gas_units: 1,
            executable: true,
            exec_note: None,
        };
        let req = TradeRequest {
            venue: ctx.venue(),
            deal_id: recorded.deal_id,
            asset: recorded.asset,
            qty: recorded.qty,
            // Quote price used as the test limit; the lag guard precedes price checks.
            worst_price: crate::core::types::OwnPx::for_test(recorded.price),
            side: Side::Sell,
            // Продажа за R без маршрута своих пулов отказана раньше отставания ленты.
            route: (!cash.is_base()).then(route),
            exit_position: true,
            remeasure: None,
            cash: cash.clone(),
            client_id: None,
        };
        let dex = BscDex::new(ctx);
        dex.p.tokens.set(&[Asset { chain: None, ticker: "USDT".into(), contract: Some(usdt.parse().unwrap()) }]);
        if let Cash::Token(r) = &cash {
            dex.p.mids.set(vec![super::pools::mids::Mid { address: r.1, ticker: r.0.to_string() }]);
        }
        dex.p.lag.set(1);
        let adapter: Box<dyn Venue> = Box::new(dex);
        tokio::spawn(async move {
            assert_eq!(std::thread::current().name(), Some(WORKER));
            let venue = std::hint::black_box(adapter.as_ref());
            let error = venue.trade(req).await.expect_err("injected BSC event-feed lag");
            assert_eq!(error.code, ErrorCode::StaleData);
            assert!(error.message.contains("данные пулов отстают"), "{}", error.message);
        })
        .await
        .unwrap();
    });
}
