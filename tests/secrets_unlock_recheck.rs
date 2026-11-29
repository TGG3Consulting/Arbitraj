//! Файл: tests/secrets_unlock_recheck.rs
//! Что делает: решение 449 (общее правило, settle-startup-locked) — отказ ТОЛЬКО из-за закрытых секретов перепроверяется
//! сразу при разблокировке. На настоящем хранилище секретов (файл, Argon2id, разблокировка — как tests/secrets_vault.rs):
//! - пул, не прочитанный из-за «Секреты не разблокированы» (pools/pool_fail.rs): пауза не растёт (как у сбоя узла), и
//!   отметка перестаёт держать пул сразу после разблокировки, задолго до конца паузы; неудача по другой причине — держит;
//! - имя ожидания (venues/bsc_dex/secrets_wait.rs waits): закрытые секреты — KEY, незаданная настройка — её имя;
//! - налоги (check/tax_wait.rs due_config): монета, ждущая KEY, берётся на наборе {KEY} (разблокировка), но не на
//!   изменении посторонней настройки;
//! - пауза повтора (secrets/wait.rs): изменение секретов после запомненного номера прерывает её сразу; без номера
//!   (круг без сбоев) — обычная пауза.
//!
//! Всё в одном тесте: номер изменения секретов — общий на процесс (secrets/vault.rs GENERATION), параллельные тесты этого
//! файла сбивали бы друг другу «до / после разблокировки».
//! Ключи пулов — адреса из записанных квитанций BSC (tests/data/receipts_2026-10-25/responses.json), монета — USDT BSC.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::secrets, arb::venues::bsc_dex::{pools::pool_fail, secrets_wait, check::tax_wait}.
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use alloy_primitives::{Address, address};
use serde_json::Value;
use zeroize::Zeroizing;

use arb::core::types::PoolRef;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::secrets::Vault;
use arb::secrets::crypto::KdfParams;
use arb::venues::bsc_dex::check::tax_pass::Why;
use arb::venues::bsc_dex::check::tax_wait::due_config;
use arb::venues::bsc_dex::pools::pool_fail::Fails;
use arb::venues::bsc_dex::secrets_wait::{self, KEY};

/// Параметры Argon2id маленькие ради скорости (как tests/secrets_vault.rs).
const P: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};
const RECEIPTS: &str = "tests/data/receipts_2026-10-25/responses.json";
/// USDT BSC.
const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");
/// Пауза и потолок изоляции пула (мс) — заведомо дольше теста: снятие отметки — только разблокировкой.
const BASE: u64 = 600_000;
const MAX: u64 = 4_800_000;

/// Два разных адреса контрактов из записанных логов (как tests/bsc_dex_pool_fail_339.rs).
fn two_pools() -> (PoolRef, PoolRef) {
    let text = std::fs::read_to_string(RECEIPTS).expect("запись квитанций");
    let v: Value = serde_json::from_str(&text).expect("JSON записи");
    let mut seen: Vec<Address> = Vec::new();
    for r in v["results"].as_array().expect("results") {
        let Some(list) = r["response"]["result"].as_array() else {
            continue;
        };
        for rc in list {
            for l in rc["logs"].as_array().into_iter().flatten() {
                let a: Address = l["address"]
                    .as_str()
                    .expect("address")
                    .parse()
                    .expect("адрес");
                if !seen.contains(&a) {
                    seen.push(a);
                }
                if seen.len() == 2 {
                    return (PoolRef::Contract(seen[0]), PoolRef::Contract(seen[1]));
                }
            }
        }
    }
    panic!("в записи меньше двух адресов");
}

/// Ошибка хранилища секретов, пока оно закрыто (secrets/vault.rs get).
fn locked_error() -> GatewayError {
    let path = std::env::temp_dir().join(format!("arb-sec-locked-{}", std::process::id()));
    Vault::locked(path).get("wallet.key").expect_err("закрыто")
}

#[tokio::test]
async fn locked_refusals_recheck_on_unlock() {
    let (locked_pool, other_pool) = two_pools();
    let locked = locked_error();
    assert_eq!(locked.code, ErrorCode::SecretsLocked);

    // Имя ожидания.
    assert_eq!(secrets_wait::waits(&locked).as_deref(), Some(KEY));
    let unset = GatewayError::not_set(None, "check.probe_usdt", "не задана");
    assert_eq!(
        secrets_wait::waits(&unset).as_deref(),
        Some("check.probe_usdt")
    );
    let node = GatewayError::new(ErrorCode::Timeout, None, "узел молчит");
    assert_eq!(secrets_wait::waits(&node), None);

    // Пул: три отказа «секреты закрыты» подряд — пауза начальная (не растёт); отказ по другой причине — растёт.
    let fails = Fails::default();
    let t0 = Instant::now();
    for _ in 0..3 {
        let (f, _) = fails.record(
            &locked_pool,
            (Some(locked.code), &locked.message),
            BASE,
            MAX,
            t0,
        );
        assert_eq!(f.pause_ms, BASE, "закрытые секреты — не неудача пула");
    }
    for _ in 0..3 {
        fails.record(
            &other_pool,
            (Some(ErrorCode::BadResponse), "откат"),
            BASE,
            MAX,
            t0,
        );
    }
    assert!(
        !fails.due(&locked_pool, t0),
        "до разблокировки пул на паузе"
    );
    assert!(!fails.due(&other_pool, t0));

    // Налоги: монета ждёт KEY.
    let waiting = vec![(USDT, "USDT".to_string(), Why::Config)];
    let names = HashMap::from([(USDT, vec![KEY.to_string()])]);
    let foreign = HashSet::from(["dex.quoter_check_s".to_string()]);
    assert!(
        due_config(&waiting, &names, &foreign).is_empty(),
        "посторонняя настройка — не повод"
    );

    // Номер до разблокировки; пауза без номера — обычная.
    let before = arb::secrets::vault::generation();
    let plain = tokio::time::timeout(
        Duration::from_millis(50),
        arb::secrets::wait::sleep_or_change(Duration::from_secs(3600), None),
    )
    .await;
    assert!(plain.is_err(), "без номера пауза не прерывается");

    // Разблокировка (создание файла открывает хранилище и меняет номер — vault.rs write → bump).
    let dir = std::env::temp_dir().join(format!("arb-sec-unlock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let v = Vault::locked(arb::secrets::file::path_in(&dir));
    v.create(Zeroizing::new("пароль-1".to_string()), P)
        .await
        .unwrap();
    assert_ne!(arb::secrets::vault::generation(), before);

    // После разблокировки: пул с отказом «секреты» — пора читать сразу (пауза 10 минут не прошла); другой — нет.
    assert!(
        fails.due(&locked_pool, t0),
        "разблокировка снимает паузу «секреты закрыты»"
    );
    assert!(!fails.due(&other_pool, t0), "чужая причина паузы держит");

    // Налоги: набор {KEY} — монета берётся.
    let mut seen = before;
    let changed = tokio::time::timeout(Duration::from_secs(5), secrets_wait::next(&mut seen))
        .await
        .expect("изменение секретов уже было — сразу");
    assert_eq!(seen, arb::secrets::vault::generation());
    assert_eq!(
        due_config(&waiting, &names, &changed),
        vec![(USDT, "USDT".to_string())]
    );

    // Пауза с номером до разблокировки — прерывается сразу.
    let quick = tokio::time::timeout(
        Duration::from_secs(5),
        arb::secrets::wait::sleep_or_change(Duration::from_secs(3600), Some(before)),
    )
    .await;
    assert!(quick.is_ok(), "секреты изменились после номера — паузы нет");
}
