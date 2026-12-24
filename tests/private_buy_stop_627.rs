//! Файл: tests/private_buy_stop_627.rs
//! Что делает: решение 627 — когда закрытая покупка не отправляется и что об этом сказано человеку. Проверяет: широкий
//! минимум не уходит в открытый канал; стоп монеты после поздно вошедшей покупки стоит в общем входе площадки, до
//! исполнителей с подписанными котировками; в сообщении — монета, сколько, кошелёк, что сделать и где снять стоп.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_price_common, private_buy_common. Настройки: числа сцены.

mod buy_bound_common;
mod private_buy_common;
mod private_buy_price_common;
mod route_common;

use alloy_primitives::{Address, B256, U256};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::coin_key::scope_id;
use arb::core::types::TradeRequest;
use arb::gateway::buy_bound;
use arb::gateway::errors::ErrorCode;
use arb::gateway::settlement_intent::{Request, scope as reserved};
use arb::venues::bsc_dex::closed::{path, stop, watch};
use arb::venues::bsc_dex::wallet::closed_row::Miss;
use buy_bound_common::{bounded, d, mark};
use private_buy_common::{HEAD, NONCE, builders_on, coin, posts_until};
use private_buy_price_common::{built, order, pools, venue};

/// Обмен со своей бронью идёт открытым каналом: широкий минимум туда не уходит, следующая покупка монеты — с прежним.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wide_minimum_never_goes_to_the_open_channel() {
    let p = pools().await;
    let (w, env, nonces) = builders_on("price-module").await;
    venue(&env, "exec.dex_slippage_pct", json!("0.5")).await;
    let old = built(&env, &p, &[1], None).await.unwrap();
    venue(&env, "send.private_buy_min_usd", json!("0.3")).await;
    let (m, at, parse) = (bounded(), &env, Default::default());
    let slot = nonces.acquire(&env.ctx).await.unwrap();
    let pools = &p;
    let worst_was = m.bound;
    let run = |r: TradeRequest| async move {
        let b = private_buy_price_common::build(at, pools, &r, &m, &[1]);
        assert!(b.coins() < m.qty * d("0.995") && b.worst == worst_was);
        let op = Request::Order(Box::new(r.clone()));
        let call = (Address::repeat_byte(0x42), vec![0xde, 0xad].into(), U256::ZERO);
        let send = path::submit(at, &slot, call, None, None, (&r, &parse));
        reserved(at.ctx.journal.db(), "д627|покупка", op, send).await
    };
    let trade = path::trade(&env.ctx, order(&env, &m), run);
    let e = buy_bound::scope(mark(&m), trade).await.err().expect("в открытый канал — отказ");
    assert_eq!(e.code, ErrorCode::NotApplicable);
    assert!(posts_until(&w, 0).await.is_empty());
    // Следующая — сразу открытый путь: минимум прежний, граница 591 снята, хотя строители готовы.
    let next = built(&env, &p, &[1], None).await.unwrap();
    assert_eq!((next.min.clone(), next.mid, next.marked), (old.min, old.mid, false));
    assert_eq!(next.worst, m.avg * d("1.005"));
    // Прежний минимум (решение 228) — большее из «ожидаемое × 0,995» и «вход / худшая цена»: без 591 второе строже.
    assert!((next.coins() - m.qty / d("1.005")).abs() < d("0.00000001") && next.coins() > m.qty * d("0.995"));
}

/// Стоп — после поиска уже исполненного ордера этой сделки и до любого нового исполнения.
#[test]
fn every_way_to_buy_passes_the_coin_stop() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/venues/bsc_dex/venue.rs");
    let text = std::fs::read_to_string(file).unwrap();
    let body = &text[text.find("async fn trade_logs(").unwrap()..];
    let at = |what: &str| body.find(what).unwrap_or_else(|| panic!("нет {what}"));
    let stop = at("closed::stop::late(");
    assert!(at("hanji::execute::prior(") < stop);
    for way in ["hanji::execute::trade(", "ext_source::trade::order(", "fermi::trade(", "hashflow::routing::trade(", "best_of::trade::trade(", "exec::trade::trade("] {
        assert!(stop < at(way), "{way}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_is_told_what_was_bought_and_where_to_lift_the_stop() {
    let (_w, env, _) = builders_on("stop-text").await;
    let (hash, asset) = (B256::repeat_byte(9), coin(0x21));
    let miss = Miss { hash, nonce: NONCE, last: HEAD, deal: "д627".into(), coin: scope_id(&asset), ticker: asset.ticker.clone() };
    // Адрес ключа сцены (пример EIP-155); 1 234,5 монеты при 9 знаках.
    let pad = |a: &str| format!("0x{:0>64}", a.trim_start_matches("0x").to_lowercase());
    let transfer = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
    let to = pad("0x9d8A62f656a8d1615C1294fd71e9CFb3E4855A4F");
    let log = json!({"address": Address::repeat_byte(0x21), "topics": [transfer, pad("0x42"), to], "data": format!("0x{:064x}", 1_234_500_000_000u64),
        "blockNumber": "0x1", "blockHash": hash, "transactionHash": hash, "transactionIndex": "0x0", "logIndex": "0x0", "removed": false});
    let mut row = json!({"status": "0x1", "blockNumber": "0x1", "gasUsed": "0x1", "effectiveGasPrice": "0x1", "logs": [log]});
    let receipt = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(watch::got(&env.ctx, &miss, &receipt).await, Some(d("1234.5")));
    // Чужое поступление или пусто — «не прочитано», а не ноль.
    row["logs"] = json!([]);
    assert_eq!(watch::got(&env.ctx, &miss, &serde_json::from_value(row).unwrap()).await, None::<Decimal>);

    let said = stop::put(&env.ctx, &miss).await;
    for part in ["DMTR", "экран «Монеты»", "Снять стоп", "coin.late_buy"] {
        assert!(said.contains(part), "{part}: {said}");
    }
}
