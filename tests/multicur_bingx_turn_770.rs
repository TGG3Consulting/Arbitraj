//! Файл: tests/multicur_bingx_turn_770.rs
//! Что делает: решение 770, П2.1 — очередь заявок на вывод BingX (решение 710): деньги — любая валюта списка биржи и та, что из
//! списка убрали, а ядро ещё держит (её возврат не кончен): USDC уступает ход монете, вставшей позже. Настоящий адаптер и транспорт, локальный сервер; ответ составлен по документации (data.id).
//! Один тест на файл: очередь — общая на процесс.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bingx, стенд bingx_rate_common.

mod bingx_rate_common;

use std::time::Duration;

use arb::core::types::{Asset, VenueId, WithdrawRequest};
use arb::gateway::symbols_quote::LoadedQuote;
use arb::settings::value::Scope;
use arb::venues::bingx::ctx::Ctx;
use arb::venues::bingx::transfers::withdraw;
use bingx_rate_common::*;
use serde_json::json;

const APPLY: &str = "/openApi/wallets/v1/capital/withdraw/apply";

fn coins(srv: &Server) -> Vec<String> {
    let of = |b: &String| b.split('&').find_map(|p| p.strip_prefix("coin=")).unwrap().to_string();
    srv.bodies.lock().unwrap().iter().map(of).collect()
}

fn spawn(ctx: &Ctx, quotes: &LoadedQuote, ticker: &'static str) -> tokio::task::JoinHandle<bool> {
    let (ctx, quotes) = (ctx.clone(), quotes.clone());
    let req = WithdrawRequest {
        venue: VenueId("bingx".into()),
        asset: Asset { ticker: ticker.into(), chain: None, contract: None },
        network: "BEP20".into(),
        address: "0x0000000000000000000000000000000000000001".into(),
        amount: "10".parse().unwrap(),
        deal_id: ticker.into(),
    };
    tokio::spawn(async move { withdraw(&ctx, &quotes, req).await.is_ok() })
}

#[tokio::test]
async fn bingx_return_does_not_jump_queue() {
    let (ctx, srv) = start("turn770").await;
    for (k, x) in [("venue.quote_asset", json!("USDT")), ("venue.quote_list", json!(["USDT"]))] {
        ctx.settings.set(k, Scope::Venue("bingx".into()), Some(x), "тест").await.unwrap();
    }
    let quotes = LoadedQuote::default();
    quotes.take("bingx", vec!["USDT".into(), "USDC".into()], &[]).unwrap();
    let ok = || (200, None, r#"{"code":0,"msg":"","data":{"id":"1"}}"#.to_string());
    srv.on(APPLY, vec![ok(), ok(), ok()]);
    let first = spawn(&ctx, &quotes, "ARTX");
    until(|| coins(&srv).len() == 1).await;
    let money = spawn(&ctx, &quotes, "USDC");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let second = spawn(&ctx, &quotes, "ZEC");
    assert!(first.await.unwrap() && second.await.unwrap() && money.await.unwrap());
    assert_eq!(coins(&srv), ["ARTX", "ZEC", "USDC"]);
}
