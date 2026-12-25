//! Файл: tests/private_buy_send_627.rs
//! Что делает: решения 627, 670 — закрытая отправка обменов Ethereum строителям (closed/*). Проверяет: покупка уходит всем
//! строителям бандлом на следующий блок и никуда больше; продажа — так же; байты обмена те же, что были в открытом канале; без
//! готовых строителей не уходит ничего; строитель, включивший откат, выключается. Строители здесь — локальные адреса, ответы —
//! примеры из их документации. Исходы — tests/private_buy_track_627.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::venues::bsc_dex::closed. Настройки: числа сцены.

mod private_buy_common;

use std::time::Duration;

use alloy_primitives::{Address, Signature, keccak256};
use serde_json::json;

use arb::core::types::{Side, TxOutcome};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::builders;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::send::check::check;
use private_buy_common::{BSC, Fate, HEAD, builders_on, builders_set, channel_on, posts, raw_of, scene, swap};

/// Подписанный обмен открытого канала — запись до правок 627.
fn recorded() -> String {
    let all: serde_json::Value = serde_json::from_str(include_str!("data/private_buy_627/before.json")).unwrap();
    raw_of(&all["ethereum"]["ethereum_public"])
}

/// Берёт ли строитель покупки (решение 667: защита выключает его только для них, channel.enabled не меняется).
fn enabled(c: &Ctx, id: &str) -> bool {
    let on = |name: &str| c.settings.flag_in(name, &Scope::Channel(id.into())).unwrap_or(false);
    assert!(on("channel.enabled"));
    !on("channel.off_for_buys")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn purchase_goes_to_every_builder_for_the_next_block_only() {
    let (w, env, nonces) = builders_on("send-buy").await;
    let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::Included);
    assert!(done.cancel.is_none() && done.cancels.is_empty());
    let sent = posts(&w, 5).await;
    for b in &builders::ALL {
        let body = &sent[b.id];
        assert_eq!(body["method"], "eth_sendBundle");
        // Точный блок, ни одного разрешённого отката, те же подписанные байты, что в открытом канале.
        assert_eq!(body["params"], json!([{"txs": [recorded()], "blockNumber": format!("{:#x}", HEAD + 1)}]), "{}", b.id);
    }
    // Подпись запроса — только там, где её ждут, ключом кошелька сделки.
    let signed = w.signatures.lock().unwrap().clone();
    assert_eq!(signed.keys().collect::<Vec<_>>(), ["eth_buildernet", "eth_quasar"]);
    for (id, head) in signed {
        let (who, sig) = head.split_once(':').unwrap();
        let body = serde_json::to_string(&sent[&id]).unwrap();
        let hash = keccak256(body.as_bytes()).to_string();
        let got = sig.parse::<Signature>().unwrap().recover_address_from_msg(hash.as_bytes()).unwrap();
        assert_eq!(got, who.parse::<Address>().unwrap(), "{id}");
    }
}

/// Решение 670: продажа уходит строителям теми же байтами; строители выключены — ни покупка, ни продажа не уходят никуда, хотя
/// открытый канал включён.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_goes_to_the_open_channel() {
    let (w, env, nonces) = builders_on("send-sell").await;
    swap(&env, &nonces, Side::Sell).await.unwrap_or_else(|e| panic!("{}", e.message));
    let sent = posts(&w, 5).await;
    assert!(builders::ALL.iter().all(|b| raw_of(&sent[b.id]) == recorded()), "{sent:?}");

    let (w, env, nonces) = builders_on("send-off").await;
    builders_set(&env.ctx, "channel.enabled", false).await;
    for side in [Side::Buy, Side::Sell] {
        let e = swap(&env, &nonces, side).await.err().expect("строителей нет");
        assert_eq!(e.code, ErrorCode::NotApplicable);
        assert!(e.message.contains("Каналы отправки"), "{}", e.message);
    }
    assert!(posts(&w, 0).await.is_empty());
    assert!(nonces.not_halted(&env.ctx).is_ok());
}

/// Нет предела невходов или паузы — покупка не уходит никуда, причина названа; продаже они не нужны: она повторяется, а не считается.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn builders_without_a_miss_limit_are_not_ready_for_purchases() {
    for name in ["send.private_miss_max", "send.private_miss_pause_s"] {
        let (w, env, nonces) = builders_on(&format!("send-{name}")).await;
        env.ctx.settings.set(name, Scope::Venue("eth_dex".into()), None, "тест").await.unwrap();
        for b in &builders::ALL {
            let why = b.lane(&env.ctx).unwrap_err();
            assert!(why.contains("не готова") && why.contains(name), "{why}");
        }
        let said = check(&env.ctx, "eth_titan").await.unwrap();
        assert!(!said.ok && said.details.contains(name), "{}", said.details);
        let e = swap(&env, &nonces, Side::Buy).await.err().expect("покупка без пределов");
        assert!(e.code == ErrorCode::NotApplicable && e.message.contains(name), "{}", e.message);
        assert!(posts(&w, 0).await.is_empty());
        swap(&env, &nonces, Side::Sell).await.unwrap_or_else(|e| panic!("{}", e.message));
        assert!(!posts(&w, 5).await.contains_key("ethereum_public"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn builders_are_not_for_other_networks() {
    let (w, url, env, nonces) = scene(BSC, "send-bsc").await;
    channel_on(&env.ctx, &url, "blockrazor", "single", None).await;
    channel_on(&env.ctx, &url, "eth_titan", "bundle", None).await;
    swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(posts(&w, 1).await.keys().collect::<Vec<_>>(), ["blockrazor"]);
    assert!(builders::infos(&env.ctx).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn builder_that_included_a_revert_is_switched_off() {
    for (extra, off) in [("Titan (titanbuilder.xyz)", 1), ("Zeus (zeusbuilder.xyz)", 5)] {
        let (w, env, nonces) = builders_on(&format!("send-revert-{off}")).await;
        *w.fate.lock().unwrap() = Fate::Reverted;
        *w.extra.lock().unwrap() = extra.into();
        let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(done.chain.outcome, TxOutcome::Reverted);
        let count = || builders::ALL.iter().filter(|b| !enabled(&env.ctx, b.id)).count();
        for _ in 0..500 {
            if count() >= off {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(count(), off, "{extra}");
        assert!(!enabled(&env.ctx, "eth_titan"));
        assert!(enabled(&env.ctx, "ethereum_public"));
    }
}
