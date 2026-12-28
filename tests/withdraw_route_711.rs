//! Файл: tests/withdraw_route_711.rs
//! Что делает: проверка механизма — решение 711: отказ вывода из-за адреса (код и текст Bitget 40938 — запись 07.11.2026,
//! tests/data/bitget_40938_2026-11-07) закрывает один путь монеты; другие пути, другие монеты и другие отказы — без изменений; повтор
//! не пишет второй раз; снятие записи открывает путь. Плюс место вызова в transfers.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::core (withdraw_route, withdraw_block), tests/deod_661_common.
mod deod_661_common;

use arb::core::types::*;
use arb::core::{withdraw_block, withdraw_route};
use arb::gateway::contract::VenueKind;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::venues::bitget::errors as bitget;
use deod_661_common::*;
use serde_json::json;

fn way(from: &str, to: &str) -> Direction {
    Direction { asset: asset(), buy_on: v(from), sell_on: v(to), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base }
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
            withdraw_route::close(&s.core, "711", &asset(), (&from, &to, None), &e).await;
        }
        assert!(open("bitget", "bingx"), "другие отказы путь не закрывают");

        for _ in 0..2 {
            withdraw_route::close(&s.core, "711", &asset(), (&from, &to, None), &refused()).await;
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
        let left = json!([withdraw_route::key(&from, &to, None)]);
        let set = |x| s.core.inner.deps.settings.set(withdraw_block::VENUES, scope.clone(), x, "тест");
        set(Some(left)).await.unwrap();
        assert!(open("bitget", "bsc_dex") && !open("bitget", "bingx"));
        set(None).await.unwrap();
        assert!(open("bitget", "bingx"));
    });
}

/// Ждёт, пока решение по пути принято (строка журнала), не дольше 10 с.
async fn decided(s: &Stand, n: usize) -> Vec<String> {
    for _ in 0..1000 {
        let rows = s.core.inner.deps.journal.list(1000, None).await.unwrap();
        let got: Vec<String> = rows.into_iter().filter(|r| r.kind == "core.withdraw_block").map(|r| r.message).collect();
        if got.len() >= n {
            return got;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("решения нет");
}

/// Получатель — биржа: пока адрес спрашивается, путь закрыт; сменился — открыт, тот же или не прочитан — закрыт.
#[test]
fn a_changed_address_of_the_exchange_keeps_the_way_open() {
    big(async {
        let s = stand("711-addr", level("0.0080", "1000")).await;
        let (from, to) = (v("bitget"), v("bingx"));
        let open = || withdraw_block::check(&s.core, &way("bitget", "bingx")).is_ok();
        let lost = || GatewayError::new(ErrorCode::Unreachable, None, "нет связи");
        for (n, fresh, stays) in [(1, Ok("0xновый".to_string()), true), (2, Err(lost()), false)] {
            let (go, ready) = tokio::sync::oneshot::channel::<()>();
            let recheck = withdraw_route::Recheck {
                old: "0xстарый".into(),
                fresh: Box::pin(async move {
                    ready.await.unwrap();
                    fresh
                }),
            };
            withdraw_route::refused(&s.core, "711", &asset(), (&from, &to, None), Some(recheck), &refused());
            assert!(!open(), "решения ещё нет — новых покупок нет");
            go.send(()).unwrap();
            decided(&s, n).await;
            for _ in 0..100 {
                if open() == stays {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert_eq!(open(), stays, "{n}");
        }
        let scope = arb::core::blacklist::coin_scope(&asset());
        s.core.inner.deps.settings.set(withdraw_block::VENUES, scope, None, "тест").await.unwrap();
        assert!(open());
        let same = withdraw_route::Recheck { old: "0xа".into(), fresh: Box::pin(async { Ok("0xа".to_string()) }) };
        withdraw_route::refused(&s.core, "711", &asset(), (&from, &to, None), Some(same), &refused());
        decided(&s, 3).await;
        assert!(!open(), "адрес тот же");
    });
}

/// Получатель — DEX: закрыт только кошелёк, на который биржа не выводит.
#[test]
fn another_wallet_of_the_dex_stays_open() {
    big(async {
        let s = stand("711-wallet", level("0.0080", "1000")).await;
        let d = way("bingx", "bsc_dex");
        let set = &s.core.inner.deps.settings;
        let a = set.accounts();
        let (mine, other) = (a.reserve_id().await.unwrap(), a.reserve_id().await.unwrap());
        for id in [&mine, &other] {
            let secret = arb::settings::accounts::edit_map::secret_name(id);
            a.add(id, &format!("К{id}"), &secret, &format!("wallet:{id}"), "тест").await.unwrap();
        }
        *s.core.inner.kinds.write().unwrap() = vec![(v("bingx"), VenueKind::Cex), (v("bsc_dex"), VenueKind::Dex)];
        a.map_set(&a.row_key("bingx", "bsc_dex"), Some(&mine), "тест").await.unwrap();
        assert_eq!(arb::core::dex_account::of_direction_now(&s.core, &d), Some(DexAccountId(mine.clone())));
        let scope = arb::core::blacklist::coin_scope(&asset());
        for (id, open) in [(&other, true), (&mine, false)] {
            let acc = DexAccountId(id.clone());
            withdraw_route::close(&s.core, "711", &asset(), (&d.buy_on, &d.sell_on, Some(&acc)), &refused()).await;
            assert_eq!(withdraw_block::check(&s.core, &d).is_ok(), open, "кошелёк {id}, свой {mine}");
            set.set(withdraw_block::VENUES, scope.clone(), None, "тест").await.unwrap();
        }
        // Кошелёк при отказе не известен — осторожная сторона: путь закрыт.
        withdraw_route::close(&s.core, "711", &asset(), (&d.buy_on, &d.sell_on, None), &refused()).await;
        assert!(withdraw_block::check(&s.core, &d).is_err());
    });
}

/// Вызов стоит в разборе отказа вывода и только у монеты сделки: возврат денег монету не закрывает.
#[test]
fn the_refused_transfer_closes_the_way() {
    let code = include_str!("../src/core/transfers.rs");
    let at = code.find("withdraw_route::refused(core, deal, asset, way, recheck, &e)").expect("подключено");
    let near = &code[..at];
    assert!(tail(near, 1100).contains("if chain {"));
    assert!(tail(near, 2500).contains("e.code == ErrorCode::InvalidAddress"));
}

/// Последние `n` байт текста по границе знака.
fn tail(text: &str, n: usize) -> &str {
    let from = (text.len().saturating_sub(n)..text.len()).find(|i| text.is_char_boundary(*i));
    &text[from.unwrap_or_default()..]
}
