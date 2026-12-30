//! Файл: tests/bingx_withdraw_turn_710.rs
//! Что делает: проверка механизма — решение 710: заявки на вывод BingX уходят по одной, следующая — через секунду после ответа на
//! прошлую; монеты раньше денег; отказ и пауза пути очередь не держат. Настоящий адаптер и транспорт, локальный сервер; ответы
//! составлены по документации (data.id), отказ 100202 — код живого случая 25.12.2026, текст 100410 — запись 26.12.2026.
//! Один тест на файл: очередь и паузы — общие на процесс.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bingx, стенд bingx_rate_common.

mod bingx_rate_common;

use std::time::{Duration, Instant};

use arb::core::types::{Asset, VenueId, WithdrawRequest};
use arb::gateway::errors::ErrorCode;
use arb::gateway::symbols_quote::LoadedQuote;
use arb::settings::value::Scope;
use arb::venues::bingx::ctx::Ctx;
use arb::venues::bingx::transfers::withdraw;
use arb::venues::bingx::withdraw_turn;
use bingx_rate_common::*;
use serde_json::json;

const APPLY: &str = "/openApi/wallets/v1/capital/withdraw/apply";

fn req(ticker: &str, deal: &str) -> WithdrawRequest {
    WithdrawRequest {
        venue: VenueId("bingx".into()),
        asset: Asset { ticker: ticker.into(), chain: None, contract: None },
        network: "BEP20".into(),
        address: "0x0000000000000000000000000000000000000001".into(),
        amount: "10".parse().unwrap(),
        deal_id: deal.into(),
    }
}

/// Монеты принятых заявок по порядку прихода на сервер.
fn coins(srv: &Server) -> Vec<String> {
    let of = |b: &String| b.split('&').find_map(|p| p.strip_prefix("coin=")).unwrap().to_string();
    srv.bodies.lock().unwrap().iter().map(of).collect()
}

fn spawn(ctx: &Ctx, ticker: &'static str, deal: &'static str) -> tokio::task::JoinHandle<Option<ErrorCode>> {
    let ctx = ctx.clone();
    tokio::spawn(async move { withdraw(&ctx, &LoadedQuote::default(), req(ticker, deal)).await.err().map(|e| e.code) })
}

#[tokio::test]
async fn withdrawals_leave_one_by_one_and_coins_go_before_money() {
    let (ctx, srv) = start("turn").await;
    let at = Scope::Venue("bingx".into());
    ctx.settings.set("venue.quote_asset", at, Some(json!("USDT")), "тест").await.unwrap();
    let ok = r#"{"code":0,"msg":"","data":{"id":"1"}}"#.to_string();
    let poor = r#"{"code":100202,"msg":"Insufficient balance"}"#.to_string();
    srv.on(APPLY, vec![(200, None, ok.clone()), (200, None, poor), (200, None, ok.clone())]);

    let t0 = Instant::now();
    let first = spawn(&ctx, "ARTX", "a1");
    until(|| coins(&srv).len() == 1).await;
    // Деньги встали в очередь раньше второй монеты — и всё равно уходят после неё.
    let money = spawn(&ctx, "USDT", "u1");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let second = spawn(&ctx, "ZEC", "a2");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(coins(&srv), ["ARTX"], "секунда после ответа ещё не прошла");
    assert_eq!(first.await.unwrap(), None);
    assert_eq!(second.await.unwrap(), Some(ErrorCode::InsufficientBalance), "отказ очередь не держит");
    assert_eq!(money.await.unwrap(), None);
    assert_eq!(coins(&srv), ["ARTX", "ZEC", "USDT"]);
    assert!(t0.elapsed() >= Duration::from_secs(2), "{:?}", t0.elapsed());

    // Путь закрыла заявка перед ними: ждавшие отказаны без запроса и без секунды на каждого (решение 684).
    srv.on(APPLY, vec![(200, None, recorded(1))]);
    let shut = spawn(&ctx, "ARTX", "a3");
    until(|| coins(&srv).len() == 4).await;
    let t1 = Instant::now();
    let late: Vec<_> = ["a4", "a5", "a6", "a7", "a8"].map(|id| spawn(&ctx, "ARTX", id)).into();
    assert_eq!(shut.await.unwrap(), Some(ErrorCode::RateLimited));
    for x in late {
        assert_eq!(x.await.unwrap(), Some(ErrorCode::RateLimited));
    }
    assert!(t1.elapsed() < Duration::from_millis(900), "{:?}", t1.elapsed());
    assert_eq!(coins(&srv).len(), 4, "во время блокировки заявка не уходит");

    // Отказ до сети отметки не оставляет: следующий ход — сразу.
    let gap = Duration::from_secs(60);
    let (turn, _) = withdraw_turn::take(true, Duration::ZERO, || false).await;
    drop(turn);
    let (turn, waited) = withdraw_turn::take(true, gap, || true).await;
    assert!(waited < Duration::from_secs(1), "закрытый путь шага не ждёт: {waited:?}");
    turn.unsent();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (turn, waited) = withdraw_turn::take(true, Duration::from_millis(300), || false).await;
    assert!(waited < Duration::from_millis(250), "отметка прежняя: {waited:?}");
    turn.unsent();

    let notes = ctx.journal.list(500, None).await.unwrap();
    assert!(notes.iter().any(|e| e.kind == "venue.withdraw_turn" && e.message.contains("u1")));
}
