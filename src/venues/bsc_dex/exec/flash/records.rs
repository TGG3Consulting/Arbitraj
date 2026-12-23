//! Файл: venues/bsc_dex/exec/flash/records.rs
//! Что делает: решение 579, этап 4 (nocex/design.md §10 п. 4; решение 566, проект 14.1 / 14.3) — записи живой симуляции
//! заёмщика FlashCycle, вшитые в сборку. Одна запись = одна строка RECORDS:
//! `rec!("flash_v1_<сеть>_live_<дата>_<метка>", "<SHA-256 summary.json>")` — каталог tests/data (его пишет
//! scripts/record_flash_sim.py на сервере сети; он же печатает готовую строку) и хеш файла summary.json. Текст файла
//! вшивается include_str!; при каждом чтении хеш текста сверяется со строкой: не совпал — запись не действует (причина в
//! тексте запрета развёртывания), т. е. подменённый или отредактированный руками файл запрет не снимает. Разбор и правило
//! приёмки — deploy_gate.rs; сверка записи с её сырыми ответами узла (raw_rpc.json) — тесты records_tests.rs (Т9).
//! Кто вызывает: exec/flash/deploy_gate.rs, тесты.
//! От чего зависит: sha2, hex.
//! Настройки: нет (факт о собранном коде и записи, не настройка торговли).

use sha2::{Digest, Sha256};

/// Вшитая запись: каталог (от корня репозитория), заявленный SHA-256 summary.json, текст summary.json.
pub struct Rec {
    pub dir: &'static str,
    pub sha256: &'static str,
    pub summary: &'static str,
}

/// Строка записи: каталог в tests/data и SHA-256 его summary.json (вывод scripts/record_flash_sim.py).
#[allow(unused_macros)] // Пока RECORDS пуст — макрос не вызывается.
macro_rules! rec {
    ($dir:literal, $sha:literal) => {
        Rec {
            dir: concat!("tests/data/", $dir),
            sha256: $sha,
            summary: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/", $dir, "/summary.json")),
        }
    };
}

/// Записи живой симуляции заёмщика по сетям. Пусто — ни одна запись ещё не вшита: развёртывание закрыто во всех сетях
/// (снятые записи ждут проверки судьи и критика в tests/data, их сверяет records_tests.rs).
/// Новая запись — одна строка `rec!(…)` и её каталог tests/data в том же коммите.
pub const RECORDS: &[Rec] = &[];

/// Что делает: SHA-256 текста (hex, строчные). Ошибок нет.
pub fn sha256_hex(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

impl Rec {
    /// Что делает: текст summary.json, если его хеш равен заявленному. Ошибки (текст): хеш не совпал.
    pub fn checked(&self) -> Result<&'static str, String> {
        let have = sha256_hex(self.summary);
        if have.eq_ignore_ascii_case(self.sha256.trim()) {
            Ok(self.summary)
        } else {
            Err(format!("{}/summary.json: SHA-256 {have} ≠ строке RECORDS {} — запись не действует", self.dir, self.sha256))
        }
    }
}

/// Что делает: тексты действующих записей (хеш сошёлся). Принимает: список записей. Ошибок нет.
pub fn texts_of(list: &[Rec]) -> Vec<&'static str> {
    list.iter().filter_map(|r| r.checked().ok()).collect()
}

/// Что делает: причины недействующих записей (хеш не сошёлся). Принимает: список записей. Ошибок нет.
pub fn broken_of(list: &[Rec]) -> Vec<String> {
    list.iter().filter_map(|r| r.checked().err()).collect()
}

/// Что делает: тексты действующих вшитых записей. Ошибок нет.
pub fn texts() -> Vec<&'static str> {
    texts_of(RECORDS)
}

/// Что делает: причины недействующих вшитых записей. Ошибок нет.
pub fn broken() -> Vec<String> {
    broken_of(RECORDS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Сверка хеша на записанном файле репозитория (tests/data/flash_v1_evm_2026-12-17/flash_evm.json — итоги evmtest
    /// заёмщика): верный хеш — запись действует; хеш другого текста — не действует, причина с каталогом.
    #[test]
    fn hash_gate_on_recorded_file() {
        let text = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/flash_v1_evm_2026-12-17/flash_evm.json"));
        let sha: &'static str = Box::leak(sha256_hex(text).into_boxed_str());
        let good = Rec { dir: "tests/data/flash_v1_evm_2026-12-17", sha256: sha, summary: text };
        assert_eq!(good.checked(), Ok(text));
        let bad = Rec { dir: good.dir, sha256: sha, summary: &text[..text.len() - 1] };
        assert!(bad.checked().is_err_and(|w| w.contains("flash_v1_evm_2026-12-17") && w.contains("не действует")));
        assert_eq!(texts_of(&[good, bad]).len(), 1);
    }

    /// Каждая вшитая строка RECORDS — каталог tests/data, хеш сходится (иначе запись молча не действовала бы).
    #[test]
    fn embedded_records_hash_ok() {
        for r in RECORDS {
            assert!(r.dir.starts_with("tests/data/flash_v1_"), "{}", r.dir);
            r.checked().unwrap();
        }
        assert!(broken().is_empty());
    }
}
