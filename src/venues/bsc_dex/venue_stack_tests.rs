//! Release regressions use the deployed 2 MiB Tokio stack. Debug tests exercise the same refusal paths.
//! The two public callbacks must propagate their local errors before sending anything.

use super::{BscDex, ctx::Place, settings_epoch};
use crate::core::types::{Asset, ChainId, DexRoute, Side, TradeRequest};
use crate::gateway::{contract::Venue, errors::ErrorCode, settlement_intent};
use crate::settings::scope::Scope;
use rust_decimal::Decimal;
use serde::Deserialize;

#[derive(Deserialize)]
struct RecordedTrade {
    route: DexRoute,
    asset: Asset,
    qty: Decimal,
    account: String,
    deal_id: String,
}

enum Callback {
    Trade,
    Settlement,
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
fn virtual_settlement_on_default_worker_stack_reaches_node_settings() {
    check_callback(Callback::Settlement, RELEASE_WORKER);
}

// Unoptimized callback construction needs more stack than the shipped release.
// The Linux release workflow runs both callbacks with the deployed stack size.
#[cfg(debug_assertions)]
#[test]
fn unoptimized_trade_and_virtual_settlement_propagate_local_refusals() {
    let debug_worker = 16 * 1024 * 1024;
    check_callback(Callback::Trade, debug_worker);
    check_callback(Callback::Settlement, debug_worker);
}

fn check_callback(callback: Callback, stack_size: usize) {
    let worker = match callback {
        Callback::Trade => "trade-stack-test",
        Callback::Settlement => "settlement-stack-test",
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .thread_name(worker)
        .thread_stack_size(stack_size)
        .build()
        .unwrap();

    runtime.block_on(async {
        let trade: RecordedTrade = serde_json::from_str(include_str!(
            "../../../tests/data/base_virtual_settlement_2026-12-03.json"
        ))
        .unwrap();
        let mut ctx = settings_epoch::tests::ctx("virtual-stack").await;
        ctx.place = Place {
            id: "base_dex",
            all: &["bsc_dex", "base_dex"],
        };
        if matches!(callback, Callback::Settlement) {
            ctx = ctx.with_account(&trade.account);
        }
        let db = ctx.journal.db().clone();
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
            worst_price: Decimal::ONE,
            route: Some(trade.route),
            exit_position: false,
            remeasure: None,
        };
        let dex = BscDex::new(ctx);
        dex.p.tokens.set(&[quote.clone(), trade.asset]);
        let adapter: Box<dyn Venue> = Box::new(dex);
        tokio::spawn(async move {
            assert_eq!(std::thread::current().name(), Some(worker));
            let venue = std::hint::black_box(adapter.as_ref());
            let (result, expected) = match callback {
                Callback::Trade => (venue.trade(req).await, "Кошелёк DEX не выбран"),
                Callback::Settlement => {
                    let intent = settlement_intent::Request::Order(Box::new(req.clone()));
                    let result = settlement_intent::scope(&db, "virtual", intent, async {
                        venue.trade_settlement_swap(req, &quote).await
                    })
                    .await;
                    (result, "bsc.node_http_rps")
                }
            };
            let error = result.expect_err("expected a local refusal");
            assert_eq!(error.code, ErrorCode::NotConfigured);
            assert!(error.message.contains(expected), "{}", error.message);
        })
        .await
        .unwrap();
    });
}
