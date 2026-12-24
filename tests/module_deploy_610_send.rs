//! Файл: tests/module_deploy_610_send.rs
//! Что проверяет: решение 610, правки П1–П4 — размещение модуля до конца настоящим путём (очередь кошелька, канал секвенсора,
//! трекер, квитанция, сверка кода, запись):
//! • обработчик сброшен после отправки (вкладку закрыли, api/detached.rs) — адрес записан, очередь свободна;
//! • второй кошелёк с тем же DEX в это время — отказ, транзакция одна;
//! • исход неизвестен — в ошибке адрес модуля и «не размещайте заново»;
//! • прежний хеш модуля заменяется новым (у книг хеш обязан быть один);
//! • DEX без официального источника адреса названа так в окне.
//!
//! Сцена и узел — tests/module_send. Отдельный файл, сцены по очереди (GATE): номер изменения секретов — один на процесс, и смена
//! ключа другим тестом между подготовкой канала и отправкой честно отменяет отправку (send/ready.rs endpoint_config).
//! Кто вызывает: cargo test. От чего зависит: exec/module/deploy.rs, api/detached.rs. Моков бота нет.

mod module_send;

use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::{Address, hex, keccak256};
use serde_json::{Value, json};

use arb::api::{detached, state::ApiError};
use arb::gateway::errors::ErrorCode;
use arb::gateway::modules::ModuleDeployReq;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::module::deploy;
use arb::venues::bsc_dex::wallet::signer;
use module_send::{blank, scene, set};

const WAIT: Duration = Duration::from_secs(60);
/// Одна сцена за раз (см. шапку).
static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Подтверждение окна: SHA-256 того, что размещается, и предел 1 Gwei.
fn confirmed(c: &Ctx, dex: &str) -> ModuleDeployReq {
    let sha256 = deploy::fresh(c, dex).unwrap_or_else(|e| panic!("{}", e.message)).sha256;
    ModuleDeployReq { dex: dex.into(), sha256, max_gas_price_wei: Some("1000000000".into()) }
}

fn saved(c: &Ctx, dex: &str, name: &str) -> Option<Value> {
    c.settings.get_exact(name, &Scope::Dex(dex.into()))
}

/// Ждёт условия, не дольше WAIT.
async fn until(what: &str, ok: impl Fn() -> bool) {
    let wait = async {
        while !ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(WAIT, wait).await.unwrap_or_else(|_| panic!("не дождались: {what}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_tab_keeps_the_address_and_a_second_wallet_is_refused() {
    const DEX: &str = "closed-tab@arbitrum";
    let _one = GATE.lock().await;
    let (net, [(env, nonces), (other, line)]) = scene(DEX, false, 60).await;
    let (c, req) = (env.ctx.clone(), confirmed(&env.ctx, DEX));
    let (e, n, r) = (env.clone(), nonces.clone(), req.clone());
    let mut handler = Box::pin(detached::run(async move { deploy::deploy(&e.ctx, (&e, &n), &r).await.map_err(ApiError::gateway) }));
    tokio::select! {
        got = &mut handler => panic!("размещение кончилось до блока: {:?}", got.map(|p| p.text).map_err(|e| e.1)),
        () = until("отправка", || !net.sent.lock().unwrap().is_empty()) => {}
    }
    drop(handler);

    let second = deploy::deploy(&other.ctx, (&other, &line), &req).await.map(|p| p.text).unwrap_err();
    assert!(second.code == ErrorCode::NotApplicable && second.message.contains("модуль этого DEX уже размещается"), "{}", second.message);

    net.landed.store(true, Ordering::SeqCst);
    until("запись dex.router", || saved(&c, DEX, "dex.router").is_some()).await;
    let address: Address = signer::address(&c).unwrap().create(0);
    assert_eq!(saved(&c, DEX, "dex.router"), Some(json!(format!("{address:#x}"))));
    let code = hex::decode(net.row["code"].as_str().unwrap()).unwrap();
    assert_eq!(saved(&c, DEX, "dex.module_runtime_hashes"), Some(json!([format!("{:#x}", keccak256(code))])), "прежний хеш остался");
    assert_eq!(net.sent.lock().unwrap().len(), 1, "размещений больше одного");
    let slot = tokio::time::timeout(WAIT, nonces.acquire(&c)).await.expect("очередь кошелька занята");
    assert!(slot.is_ok(), "очередь кошелька остановлена");
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_outcome_names_the_future_address() {
    const DEX: &str = "unknown-outcome@arbitrum";
    let _one = GATE.lock().await;
    let (net, [(env, nonces), _]) = scene(DEX, true, 8).await;
    let c = &env.ctx;
    let e = deploy::deploy(c, (&env, &nonces), &confirmed(c, DEX)).await.map(|p| p.text).unwrap_err();
    println!("{}", e.message);
    assert_eq!((e.code, net.sent.lock().unwrap().len()), (ErrorCode::OutcomeUnknown, 1), "{}", e.message);
    let address = format!("{:#x}", signer::address(c).unwrap().create(0));
    for part in [address.as_str(), "не размещайте заново", "Записать после проверки"] {
        assert!(e.message.contains(part), "нет «{part}»: {}", e.message);
    }
    assert_eq!(saved(c, DEX, "dex.router"), None);
}

#[tokio::test]
async fn a_dex_without_an_official_source_is_named_so() {
    let c = blank("note").await;
    set(&c, "dex.evm_chain_id", Scope::Venue("arb_dex".into()), json!(42161)).await;
    for id in ["lighter-v1", "brownfi-v2", "brownfi-v3"] {
        let note = deploy::note(&c, &format!("{id}@arbitrum")).unwrap_or_default();
        assert!(note.contains("нет официального источника адреса"), "{id}: {note}");
    }
    assert_eq!(deploy::note(&c, "clober-v1@arbitrum"), None);
}
