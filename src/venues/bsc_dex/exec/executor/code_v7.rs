//! Файл: venues/bsc_dex/exec/executor/code_v7.rs
//! Что делает: решение 584 (Б) — артефакты исполнителя v7 из contracts/out/v7/ (CI-сборка contracts/build-v7.mjs): фронт
//! ArbExecutor (= ArbExecutorV7.sol), движок ArbExecutorV6Engine (v6 побайтно — engine == code::engine_v6) и модуль
//! ArbExecutorV7Native (нативная currency0 шагов UNI_V4 и — дополнение И — INF_CL / INF_BIN). Каждый файл — после сверки
//! SHA-256 с out/v7/ArbExecutor.sha256 (code::checked_in), как v6.
//! - runtime / engine / module — коды в сети (сверка развёрнутого — onchain.rs inspect; сухая сделка — dry.rs);
//! - creation — код транзакции создания с аргументом wnative (кнопка «Развернуть исполнитель», dex.executor_deploy_version
//!   = v7; одна CREATE — фронт сам создаёт движок nonce 1 и модуль nonce 2);
//! - runtime_set / runtime_codes — SHA-256 и коды [фронт, движок, модуль] в порядке коллектора займа (579 эт. 4: tools/flash_record/
//!   flash_versions.py, exec/flash/exec_set.rs runtime_set — ветка V7 вызывает эту функцию);
//! - bound — Б4: запись приёмки v7 (README З7) привязана к ЭТОЙ сборке, только если несёт ровно по одной строке
//!   «SHA-256 runtime фронта: <sha>», «SHA-256 runtime движка: <sha>», «SHA-256 runtime модуля: <sha>» и все три равны
//!   артефактам (live_record.rs; сменили модуль — запись «не той сборки», класс 19N не принят).
//! Кто вызывает: exec/executor/{code, onchain, dry, live_record, deploy}.rs, exec/flash/{code, exec_set}.rs, тесты.
//! От чего зависит: exec/executor/code.rs (checked_in, recorded_in), contracts/out/v7/*.
//! Настройки: нет.

use alloy_primitives::{Address, B256, Bytes};

use super::code;

const SHA: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/v7/ArbExecutor.sha256"));
const RUNTIME: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/v7/ArbExecutor.bin-runtime"));
const BIN: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/v7/ArbExecutor.bin"));
const ENGINE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/v7/ArbExecutorV6Engine.bin-runtime"));
const MODULE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/v7/ArbExecutorV7Native.bin-runtime"));

/// Строки README записи приёмки v7 (Б4): фронт, движок, модуль.
pub const MARKS: [&str; 3] = ["SHA-256 runtime фронта:", "SHA-256 runtime движка:", "SHA-256 runtime модуля:"];

/// Что делает: код в сети фронта v7. Ошибки (текст): хеш не записан / не совпал, не hex.
pub fn runtime() -> Result<Bytes, String> {
    code::checked_in(SHA, "v7/ArbExecutor.bin-runtime", "ArbExecutor.bin-runtime", RUNTIME)
}

/// Что делает: код в сети движка v7 (= движок v6 побайтно; иначе ошибка — сборка не та). Ошибки (текст): как runtime.
pub fn engine() -> Result<Bytes, String> {
    let e = code::checked_in(SHA, "v7/ArbExecutorV6Engine.bin-runtime", "ArbExecutorV6Engine.bin-runtime", ENGINE)?;
    if e != code::engine_v6()? {
        return Err("contracts/out/v7: движок не равен движку v6 (out/v6) — пересоберите build-v7.mjs".into());
    }
    Ok(e)
}

/// Что делает: код в сети модуля ArbExecutorV7Native. Ошибки (текст): как runtime.
pub fn module() -> Result<Bytes, String> {
    code::checked_in(SHA, "v7/ArbExecutorV7Native.bin-runtime", "ArbExecutorV7Native.bin-runtime", MODULE)
}

/// Что делает: SHA-256 артефактов [фронт, движок, модуль] из out/v7/ArbExecutor.sha256. None — строки нет. Ошибок нет.
pub fn runtime_set() -> Option<Vec<&'static str>> {
    Some(vec![
        code::recorded_in(SHA, "ArbExecutor.bin-runtime")?,
        code::recorded_in(SHA, "ArbExecutorV6Engine.bin-runtime")?,
        code::recorded_in(SHA, "ArbExecutorV7Native.bin-runtime")?,
    ])
}

/// Что делает: коды в сети [фронт, движок, модуль] — сверенные артефакты, тот же порядок, что runtime_set (займ 579 эт. 4:
/// exec/flash/exec_set.rs runtime_codes — ветка V7 вызывает эту функцию; запись подмены кода в raw_rpc.json). None — артефакт
/// не сверен. Ошибок нет.
pub fn runtime_codes() -> Option<Vec<Bytes>> {
    Some(vec![runtime().ok()?, engine().ok()?, module().ok()?])
}

/// Что делает: SHA-256 кода в сети фронта v7 (запись приёмки, live_rule bound). Ошибок нет.
pub fn runtime_sha256() -> Option<&'static str> {
    code::recorded_in(SHA, "ArbExecutor.bin-runtime")
}

/// Что делает: Б4 — README записи несёт три строки SHA этой сборки (см. шапку). Принимает: README. Ошибок нет.
pub fn bound(readme: &str) -> bool {
    let Some(want) = runtime_set() else {
        return false;
    };
    MARKS.iter().zip(want).all(|(mark, sha)| {
        let mut found = readme
            .lines()
            .filter_map(|l| l.split_once(mark).map(|(_, tail)| tail.split_whitespace().next().unwrap_or_default()));
        matches!((found.next(), found.next()), (Some(have), None) if have.eq_ignore_ascii_case(sha))
    })
}

/// Что делает: код транзакции создания v7 с аргументом constructor(address wrappedNative). Ошибки (текст): как runtime.
pub fn creation(wnative: Address) -> Result<Bytes, String> {
    let mut v = code::checked_in(SHA, "v7/ArbExecutor.bin", "ArbExecutor.bin", BIN)?.to_vec();
    v.extend_from_slice(B256::left_padding_from(wnative.as_slice()).as_slice());
    Ok(Bytes::from(v))
}

/// Что делает: SHA-256 кода создания v7 (подпись кнопки развёртывания). Ошибок нет.
pub fn deploy_sha256() -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(BIN.as_bytes()))
}

/// Что делает: слот хранилища фронта v7 с адресом модуля (`native4`, раскладка ArbExecutor.layout.json: слот 3 —
/// build-v7.mjs сверяет). Ошибок нет.
pub fn module_slot() -> B256 {
    B256::from(alloy_primitives::U256::from(3u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Артефакты out/v7 сверены по хешам; движок = v6; три SHA в порядке коллектора займа; привязка README — только
    /// при всех трёх строках этой сборки (сменили SHA модуля — запись не привязана).
    #[test]
    fn artifacts_and_record_binding() {
        assert!(runtime().is_ok() && engine().is_ok() && module().is_ok());
        let set = runtime_set().unwrap();
        assert_eq!(set.len(), 3);
        assert_eq!(Some(set[1]), code::engine_sha256_v6(), "движок v7 = движок v6");
        let codes = runtime_codes().unwrap();
        assert_eq!(codes.len(), set.len(), "коды и хеши — одни артефакты, один порядок");
        assert_eq!((codes[0].clone(), codes[2].clone()), (runtime().unwrap(), module().unwrap()));
        let readme = |m: &str| format!("- {} {}\n- {} {}\n- {} {}\n", MARKS[0], set[0], MARKS[1], set[1], MARKS[2], m);
        assert!(bound(&readme(set[2])));
        assert!(!bound(&readme(&"0".repeat(64))), "сменили SHA модуля — запись не той сборки");
        assert!(!bound(&format!("- {} {}\n", MARKS[0], set[0])), "без строк движка и модуля");
    }
}
