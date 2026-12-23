//! Файл: venues/bsc_dex/exec/flash/code.rs
//! Что делает: решение 566 (4.5 «Сборка и сверка», К10, И15) — артефакты заёмщика FlashCycle из репозитория
//! (contracts/out/flash/, собраны contracts/build-flash.mjs в CI): код создания, код в сети, раскладка хранилища и
//! проверка SHA-256 каждого файла по FlashCycle.sha256 (не совпал — байткод не используется). Код транзакции создания
//! = код создания + abi.encode(bytes executorCreation) — конструктор создаёт исполнитель v5 / v6 кода из
//! contracts/out/ (exec/executor/code.rs creation_for) — владелец исполнителя = заёмщик. Хеш подтверждения человека —
//! SHA-256 кода создания заёмщика вместе с хешем кода создания исполнителя выбранной версии.
//! Кто вызывает: exec/flash/{onchain, deploy}.rs, exec/cycle_dry_flash.rs, тесты.
//! От чего зависит: exec/executor/code.rs (creation_for, deploy_sha256), sha2, contracts/out/flash/*.
//! Настройки: нет.

use alloy_primitives::{Address, B256, Bytes, U256};
use sha2::{Digest, Sha256};

use super::super::executor::code::{self as exec_code, Version};

const BIN: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/flash/FlashCycle.bin"));
const RUNTIME: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/flash/FlashCycle.bin-runtime"));
const LAYOUT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/flash/FlashCycle.layout.json"));
const SHA: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/flash/FlashCycle.sha256"));

/// Что делает: записанный хеш файла из FlashCycle.sha256. Ошибок нет (None — строки нет).
fn recorded(name: &str) -> Option<&'static str> {
    SHA.lines().filter_map(|l| l.split_once("  ")).find(|(_, n)| *n == name).map(|(h, _)| h)
}

/// Что делает: содержимое артефакта после сверки хеша, hex → байты. Ошибки (текст): хеш не записан / не совпал, не hex.
fn checked(name: &str, text: &str) -> Result<Bytes, String> {
    let have = hex::encode(Sha256::digest(text.as_bytes()));
    match recorded(name) {
        Some(want) if want == have => {}
        Some(want) => return Err(format!("contracts/out/flash/{name}: SHA-256 {have} ≠ записанному {want}")),
        None => return Err(format!("contracts/out/flash/FlashCycle.sha256: нет хеша {name}")),
    }
    hex::decode(text.trim()).map(Bytes::from).map_err(|e| format!("contracts/out/flash/{name}: не hex ({e})"))
}

/// Что делает: код заёмщика в сети (эталон сверки, подмена в сухой сделке). Ошибки: как checked.
pub fn runtime() -> Result<Bytes, String> {
    checked("FlashCycle.bin-runtime", RUNTIME)
}

/// Что делает: SHA-256 эталона кода в сети (к нему привязана запись живой симуляции, deploy_gate.rs). Ошибок нет.
pub fn runtime_sha256() -> Option<&'static str> {
    recorded("FlashCycle.bin-runtime")
}

/// Что делает: версия компилятора (первая строка FlashCycle.sha256 «solc …»). Ошибок нет.
pub fn solc() -> &'static str {
    SHA.lines().next().and_then(|l| l.strip_prefix("solc ")).unwrap_or_default()
}

/// Что делает: хеш подтверждения развёртывания — SHA-256(код создания заёмщика (hex) + «:» + хеш кода создания
/// исполнителя версии v). Ошибок нет.
pub fn deploy_sha256(v: Version) -> String {
    let mut h = Sha256::new();
    h.update(BIN.as_bytes());
    h.update(b":");
    h.update(exec_code::deploy_sha256(v).as_bytes());
    hex::encode(h.finalize())
}

/// Что делает: код транзакции создания заёмщика: код создания + abi.encode(bytes executorCreation) (слово смещения 32,
/// слово длины, данные с дополнением нулями до 32 байт — Solidity ABI spec, «Formal Specification of the Encoding»).
/// Принимает: версию исполнителя, обёртку натива. Ошибки (текст): артефакты не сверены.
pub fn creation(v: Version, wnative: Address) -> Result<Bytes, String> {
    let exec = exec_code::creation_for(v, wnative)?;
    let mut out = checked("FlashCycle.bin", BIN)?.to_vec();
    out.extend_from_slice(&U256::from(32).to_be_bytes::<32>());
    out.extend_from_slice(&U256::from(exec.len()).to_be_bytes::<32>());
    out.extend_from_slice(&exec);
    out.resize(out.len() + (32 - exec.len() % 32) % 32, 0);
    Ok(out.into())
}

/// Что делает: слоты owner и executor из раскладки (К10: owner — слот 0, executor — слот 1, смещение 0). Ошибки
/// (текст): раскладка не сверена или не та.
pub fn slots() -> Result<(B256, B256), String> {
    let have = hex::encode(Sha256::digest(LAYOUT.as_bytes()));
    if recorded("FlashCycle.layout.json") != Some(have.as_str()) {
        return Err("contracts/out/flash/FlashCycle.layout.json: SHA-256 не совпал с записанным".into());
    }
    let v: serde_json::Value = serde_json::from_str(LAYOUT).map_err(|e| format!("раскладка заёмщика: {e}"))?;
    let slot = |label: &str| -> Result<B256, String> {
        let var = v["storage"]
            .as_array()
            .and_then(|a| a.iter().find(|s| s["label"] == label))
            .ok_or_else(|| format!("раскладка заёмщика: нет {label}"))?;
        if var["offset"].as_u64() != Some(0) {
            return Err(format!("раскладка заёмщика: {label} не с начала слота"));
        }
        let n: U256 = var["slot"].as_str().and_then(|s| s.parse().ok()).ok_or("раскладка заёмщика: слот не число")?;
        Ok(B256::from(n))
    };
    Ok((slot("owner")?, slot("executor")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// К10, И15: артефакты сверены по хешам, раскладка owner = 0, executor = 1; код создания несёт код исполнителя
    /// целиком (смещение 32, длина, данные).
    #[test]
    fn artifacts_and_layout() {
        assert!(!runtime().unwrap().is_empty());
        let (o, x) = slots().unwrap();
        assert_eq!((o, x), (B256::from(U256::ZERO), B256::from(U256::from(1))));
        let w = Address::repeat_byte(0x11);
        for v in [Version::V5, Version::V6, Version::V7] {
            let Ok(exec) = exec_code::creation_for(v, w) else { continue };
            let c = creation(v, w).unwrap();
            let bin = checked("FlashCycle.bin", BIN).unwrap();
            assert_eq!(&c[..bin.len()], &bin[..]);
            assert_eq!(U256::from_be_slice(&c[bin.len() + 32..bin.len() + 64]), U256::from(exec.len()));
            assert_eq!(&c[bin.len() + 64..bin.len() + 64 + exec.len()], &exec[..]);
            assert_eq!(c.len() % 32, bin.len() % 32);
            assert_ne!(deploy_sha256(v), exec_code::deploy_sha256(v));
        }
    }
}
