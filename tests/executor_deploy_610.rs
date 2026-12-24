//! Файл: tests/executor_deploy_610.rs
//! Что проверяет: решение 610, правки критики — развёртывание исполнителя кнопкой настоящим путём (очередь, канал,
//! трекер, квитанция, сверка кода), когда итог не установлен:
//! • исход отправки неизвестен — в ошибке, журнале и уведомлении адрес по nonce факта транзакции и «не размещайте заново»;
//! • транзакция в блоке, а узел не отдал код — не ошибка, а итог «не принят» с адресом и причиной.
//!
//! Сцена и узел — tests/module_send (сцены по очереди, GATE — как в module_deploy_610_send.rs). Отправки в сеть нет.
//! Кто вызывает: cargo test. От чего зависит: exec/executor/deploy.rs, exec/deploy_unknown.rs. Моков бота нет.

mod module_send;

use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::Address;
use serde_json::json;
use tokio::sync::mpsc;

use arb::core::types::TxOutcome;
use arb::gateway::core_out_must::MustOut;
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::executor::{code, deploy};
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::wallet::signer;
use module_send::{scene, set};

/// Одна сцена за раз.
static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Обёртка Arbitrum One (docs/notes/arbitrum/dex-settings-arbitrum.md §0).
const WETH: &str = "0x82aF49447D8a07e3bd95BD0d56f35241523fBab1";

/// Обёртка задана, канал ядра подключён. Возвращает: обёртку, SHA-256 подтверждения, канал ядра.
async fn ready(env: &Env) -> (Address, String, mpsc::Receiver<MarketEvent>) {
    set(&env.ctx, "dex.native_wrapped", Scope::Venue("arb_dex".into()), json!(WETH)).await;
    let (tx, rx) = mpsc::channel(64);
    env.stats.set_out(MustOut::new(tx, &env.ctx.settings, &env.ctx.journal));
    let version = code::deploy_version(&env.ctx).unwrap();
    (WETH.parse().unwrap(), code::deploy_sha256(version), rx)
}

/// Текст `text` — и в журнале dex.executor, и в уведомлении executor.deployed.
async fn told(env: &Env, rx: &mut mpsc::Receiver<MarketEvent>, text: &str) {
    let log = env.ctx.journal.list(100, None).await.unwrap();
    assert!(log.iter().any(|x| x.kind == "dex.executor" && x.message == text), "в журнале нет: {text}");
    let notice = async {
        while let Some(ev) = rx.recv().await {
            if matches!(&ev, MarketEvent::Notice { code, text: t, .. } if code == "executor.deployed" && t == text) {
                return;
            }
        }
        panic!("канал ядра закрыт");
    };
    tokio::time::timeout(Duration::from_secs(5), notice).await.expect("уведомления нет");
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_outcome_tells_the_address_everywhere() {
    let _one = GATE.lock().await;
    let (net, [(env, nonces), _]) = scene("executor-unknown@arbitrum", true, 8).await;
    let (wrapped, sha, mut rx) = ready(&env).await;
    let q = Parts::new(env.ctx.clone()).quoting();
    let e = deploy::deploy(&q, &env, &nonces, (&sha, wrapped)).await.map(|d| d.text).unwrap_err();
    assert_eq!((e.code, net.sent.lock().unwrap().len()), (ErrorCode::OutcomeUnknown, 1), "{}", e.message);
    let nonce = e.tx.as_ref().expect("факт транзакции").nonce;
    let address = format!("{:#x}", signer::address(&env.ctx).unwrap().create(nonce));
    for part in [address.as_str(), "не размещайте заново", "Проверить подключение"] {
        assert!(e.message.contains(part), "нет «{part}»: {}", e.message);
    }
    told(&env, &mut rx, &e.message).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_failure_after_the_block_keeps_the_contract() {
    let _one = GATE.lock().await;
    let (net, [(env, nonces), _]) = scene("executor-mute@arbitrum", false, 60).await;
    let (wrapped, sha, mut rx) = ready(&env).await;
    let q = Parts::new(env.ctx.clone()).quoting();
    net.mute.store(true, Ordering::SeqCst);
    let mined = async {
        while net.sent.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        net.landed.store(true, Ordering::SeqCst);
    };
    let run = deploy::deploy(&q, &env, &nonces, (&sha, wrapped));
    let (got, ()) = tokio::time::timeout(Duration::from_secs(60), async { tokio::join!(run, mined) }).await.expect("не дождались");
    let d = got.unwrap_or_else(|e| panic!("ошибка вместо итога: {}", e.message));
    assert_eq!((d.code_ok, d.chain.outcome), (false, TxOutcome::Included), "{}", d.text);
    assert_eq!(d.address, signer::address(&env.ctx).unwrap().create(d.chain.nonce));
    for part in [format!("{:#x}", d.address).as_str(), "не принят", "нет ответа", "не размещайте заново"] {
        assert!(d.text.contains(part), "нет «{part}»: {}", d.text);
    }
    told(&env, &mut rx, &d.text).await;
}
