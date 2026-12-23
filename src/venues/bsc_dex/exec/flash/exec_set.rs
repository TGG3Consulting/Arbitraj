//! Файл: venues/bsc_dex/exec/flash/exec_set.rs
//! Что делает: решение 579, этап 4 (поручение координатора: займ и с исполнителем v7 решения 584) — коды исполнителя,
//! которые конструктор заёмщика FlashCycle развернёт внутри для версии dex.executor_deploy_version: SHA-256 фронта и
//! доп. кодов в порядке таблицы коллектора tools/flash_record/flash_versions.py (фронт, затем доп. коды). Запись живой
//! симуляции (поле executor_runtime_sha256) принимается только при совпадении этого списка (deploy_gate.rs): запись,
//! снятая на другом коде исполнителя той же версии, займ не открывает. ЕДИНСТВЕННАЯ точка версий займа: v5 — фронт; v6 —
//! фронт и движок; v7 (решение 584) — фронт contracts/out/v7/ArbExecutor.bin-runtime, движок (= v6 побайтно) и модуль
//! v7/ArbExecutorV7Native.bin-runtime (exec/executor/code_v7.rs runtime_set, runtime_codes); версия без ветки — None
//! (запись не принимается, развёртывание закрыто — «ждёт записи»). runtime_codes — те же коды байтами.
//! Кто вызывает: exec/flash/deploy_gate.rs, exec/flash/records_tests.rs.
//! От чего зависит: exec/executor/code_v7.rs, exec/executor/code.rs (runtime_sha256_of, engine_sha256_v6 — хеши из *.sha256 артефактов).
//! Настройки: нет.

use alloy_primitives::Bytes;

use super::super::executor::code::{self as exec_code, Version};

/// Что делает: SHA-256 кодов исполнителя версии v внутри заёмщика [фронт, доп. коды]. None — версия займом не
/// поддержана или артефакт без записанного хеша. Ошибок нет.
pub fn runtime_set(v: Version) -> Option<Vec<&'static str>> {
    match v {
        Version::V5 => Some(vec![exec_code::runtime_sha256_of(Version::V5)?]),
        Version::V6 => Some(vec![exec_code::runtime_sha256_of(Version::V6)?, exec_code::engine_sha256_v6()?]),
        Version::V7 => super::super::executor::code_v7::runtime_set(),
        _ => None,
    }
}

/// Что делает: коды исполнителя версии v внутри заёмщика [фронт, доп. коды] — сверенные артефакты сборки (тот же
/// порядок, что runtime_set; В2 критики этапа 4: тест Т9 сверяет с ними код подмены в raw_rpc.json записи). None — как
/// runtime_set. Ошибок нет: артефакт не сверен — None.
pub fn runtime_codes(v: Version) -> Option<Vec<Bytes>> {
    match v {
        Version::V5 => Some(vec![exec_code::runtime_of(Version::V5).ok()?]),
        Version::V6 => Some(vec![exec_code::runtime_of(Version::V6).ok()?, exec_code::engine_v6().ok()?]),
        Version::V7 => super::super::executor::code_v7::runtime_codes(),
        _ => None,
    }
}

/// Что делает: список записи совпал со списком версии (порядок важен, регистр hex — нет). Ошибок нет.
pub fn matches(v: Version, list: &[String]) -> bool {
    runtime_set(v).is_some_and(|want| {
        want.len() == list.len() && want.iter().zip(list).all(|(w, h)| w.eq_ignore_ascii_case(h))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Хеши — из записанных *.sha256 артефактов: v5 — фронт, v6 — фронт и движок, v7 — фронт, движок, модуль; прочие версии займом не открываются.
    #[test]
    fn sets_by_version() {
        assert_eq!(runtime_set(Version::V5).map(|l| l.len()), Some(1));
        assert_eq!(runtime_set(Version::V6).map(|l| l.len()), Some(2));
        assert_eq!(runtime_set(Version::V7).map(|l| l.len()), Some(3), "v7 — фронт, движок, модуль");
        assert!(runtime_set(Version::V4).is_none());
        let v6: Vec<String> = runtime_set(Version::V6).unwrap().iter().map(|s| s.to_uppercase()).collect();
        assert!(matches(Version::V6, &v6));
        assert!(!matches(Version::V6, &v6[..1]));
        assert!(!matches(Version::V5, &v6[..1]), "фронт v6 — не код v5");
        // Коды и хеши — одни и те же артефакты (SHA-256 текста файла = записанная строка *.sha256).
        assert_eq!(runtime_codes(Version::V6).map(|c| c.len()), Some(2));
        assert_eq!(runtime_codes(Version::V7).map(|c| c.len()), Some(3));
        assert!(runtime_codes(Version::V4).is_none());
    }
}
