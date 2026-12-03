use crate::core::types::{Asset, ChainId, DexRoute, RouteMode, Side, TradeRequest};
use crate::gateway::{contract::Venue, errors::ErrorCode, settlement_intent};
use crate::settings::scope::Scope;
use rust_decimal::Decimal;

#[test]
fn base_settlement_callback() {
    let mib: usize = std::env::var("ARB_WORKER_MIB").unwrap().parse().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all().worker_threads(2).thread_name("dec3-probe")
        .thread_stack_size(mib * 1024 * 1024).build().unwrap();
    rt.block_on(async {
        let mut ctx = super::settings_epoch::tests::ctx("dec3-settlement").await;
        ctx.place = super::ctx::Place { id: "base_dex", all: &["bsc_dex", "base_dex"] };
        let mode = std::env::var("ARB_CALLBACK").unwrap();
        let ctx = if mode == "trade" { ctx } else { ctx.with_account("fixture") };
        let db = ctx.journal.db().clone();
        let quote = Asset {
            chain: Some(ChainId("base".into())), ticker: "USDC".into(),
            contract: Some("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".parse().unwrap()),
        };
        let target = Asset {
            chain: quote.chain.clone(), ticker: "VIRTUAL".into(),
            contract: Some("0x0b3e328455c4059eeb9e3f84b5543f74e24e7e1b".parse().unwrap()),
        };
        for (k, v) in [("venue.quote_asset", "USDC"), ("dex.chain", "base"),
                        ("dex.settlement_contract", "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913")] {
            ctx.settings.set(k, Scope::Venue("base_dex".into()), Some(serde_json::json!(v)), "audit").await.unwrap();
        }
        let req = TradeRequest {
            deal_id: "20261203102024973VIRTUAL".into(), venue: ctx.venue(), asset: target.clone(),
            side: Side::Buy, qty: Decimal::ONE, worst_price: Decimal::ONE,
            route: (mode == "direct").then_some(DexRoute {
                mode: RouteMode::Direct, legs: vec![], block: 1, gas_units: 1, executable: true, exec_note: None,
            }), exit_position: false, remeasure: None,
        };
        let dex = super::BscDex::new(ctx);
        dex.p.tokens.set(&[quote.clone(), target]);
        let adapter: Box<dyn Venue> = Box::new(dex);
        tokio::spawn(async move {
            assert_eq!(std::thread::current().name(), Some("dec3-probe"));
            eprintln!("probe_worker=dec3-probe requested_stack_mib={mib} callback={mode}");
            let callback = std::hint::black_box(adapter.as_ref());
            let result = if mode == "trade" {
                callback.trade(req).await
            } else {
                let operation = settlement_intent::Request::Order(Box::new(req.clone()));
                settlement_intent::scope(&db, "fixture", operation, async {
                    callback.trade_settlement_swap(req, &quote).await
                }).await
            };
            let err = result.err().expect("isolated negative control must return an error");
            eprintln!("callback_return={:?} message={}", err.code, err.message);
            match mode.as_str() {
                "trade" => assert_eq!(err.code, ErrorCode::NotConfigured),
                "settlement" => assert_eq!(err.code, ErrorCode::NoRoute),
                "direct" => {},
                _ => panic!("unexpected callback"),
            }
        }).await.unwrap();
    })
}
