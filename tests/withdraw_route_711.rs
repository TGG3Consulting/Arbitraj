//! Файл: tests/withdraw_route_711.rs
//! Что делает: проверка механизма — решение 711: отказ вывода из-за адреса (код и текст Bitget 40938 — запись 07.11.2026,
//! tests/data/bitget_40938_2026-11-07) закрывает один путь монеты; другие пути, другие монеты и другие отказы — без изменений; повтор
//! не пишет второй раз; снятие записи открывает путь. Плюс место вызова в transfers.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::core (withdraw_route, withdraw_block), tests/deod_661_common.
mod deod_661_common;

use arb::core::types::*;
use arb::core::{withdraw_block, withdraw_route};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::venues::bitget::errors as bitget;
use deod_661_common::*;
use serde_json::json;

fn way(from: &str, to: &str) -> Direction {
    Direction { asset: asset(), buy_on: v(from), sell_on: v(to) }
}

/// Записанный отказ Bitget, разобранный адаптером.
fn refused() -> GatewayError {
    let raw = include_str!("data/bitget_40938_2026-11-07/withdraw_rejected.jsonl").lines().next().unwrap();
    let row: serde_json::Value = serde_json::from_str(raw).unwrap();
    let e = bitget::from_code(400, row["code"].as_str().unwrap(), row["msg"].as_str().unwrap(), bitget::Op::Withdraw, raw);
    assert_eq!(e.code, ErrorCode::InvalidAddress);
    e
}

#[test]
fn an_address_refusal_closes_only_this_way() {
    big(async {
        let s = stand("711-way", level("0.0080", "1000")).await;
        let (from, to) = (v("bitget"), v("bingx"));
        let open = |f: &str, t: &str| withdraw_block::check(&s.core, &way(f, t)).is_ok();
        assert!(open("bitget", "bingx"));
        for code in [ErrorCode::WithdrawLocked, ErrorCode::RateLimited, ErrorCode::AccountRestricted] {
            let e = GatewayError::new(code, Some(from.clone()), "другой отказ");
            withdraw_route::close(&s.core, "711", &asset(), (&from, &to), &e).await;
        }
        assert!(open("bitget", "bingx"), "другие отказы путь не закрывают");

        for _ in 0..2 {
            withdraw_route::close(&s.core, "711", &asset(), (&from, &to), &refused()).await;
        }
        let why = withdraw_block::check(&s.core, &way("bitget", "bingx")).unwrap_err();
        assert!(why.contains("bitget → bingx закрыт") && why.contains("address book"), "{why}");
        assert!(open("bitget", "bsc_dex") && open("bingx", "bitget") && open("gate", "bingx"));
        let mut other = way("bitget", "bingx");
        other.asset.contract = Some(alloy_primitives::Address::repeat_byte(0x67));
        assert!(withdraw_block::check(&s.core, &other).is_ok(), "другая монета");
        let rows = s.core.inner.deps.journal.list(1000, None).await.unwrap();
        assert_eq!(rows.iter().filter(|r| r.kind == "core.withdraw_block").count(), 1, "одна запись на путь");

        // Закрытая биржа рядом с закрытым путём: обе записи живут в одном списке.
        let gone = GatewayError::new(ErrorCode::WithdrawRejected, Some(from.clone()), "монета закрыта");
        withdraw_block::close(&s.core, "711", &asset(), &from, &(&gone).into()).await;
        assert!(!open("bitget", "bsc_dex") && !open("bitget", "bingx"));
        // Человек нажал «Открыть» у биржи — путь остался закрыт; снял и его — открыто.
        let scope = arb::core::blacklist::coin_scope(&asset());
        let left = json!([withdraw_route::key(&from, &to)]);
        let set = |x| s.core.inner.deps.settings.set(withdraw_block::VENUES, scope.clone(), x, "тест");
        set(Some(left)).await.unwrap();
        assert!(open("bitget", "bsc_dex") && !open("bitget", "bingx"));
        set(None).await.unwrap();
        assert!(open("bitget", "bingx"));
    });
}

/// Вызов стоит в разборе отказа вывода и только у монеты сделки: возврат денег монету не закрывает.
#[test]
fn the_refused_transfer_closes_the_way() {
    let code = include_str!("../src/core/transfers.rs");
    let at = code.find("withdraw_route::close(core, deal, asset, (from, to), &e)").expect("подключено");
    let near = &code[..at];
    assert!(near[near.len() - 80..].contains("if chain {"));
    assert!(near[near.len() - 1500..].contains("e.code == ErrorCode::InvalidAddress"));
}
