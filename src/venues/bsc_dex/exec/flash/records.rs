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
macro_rules! rec {
    ($dir:literal, $sha:literal) => {
        Rec {
            dir: concat!("tests/data/", $dir),
            sha256: $sha,
            summary: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/", $dir, "/summary.json")),
        }
    };
}

/// Записи живой симуляции заёмщика по сетям (исполнитель v5, _v6 — v6; usd и wnative — пустой
/// круг, cycle — круг через два пула). v6 в Ethereum и Base не вшита: приёмки исполнителя v6 там нет (суд 23.12).
/// Снятые, но не проверенные судьёй и критиком записи лежат в tests/data и сюда не входят (их сверяет records_tests.rs).
/// Новая запись — одна строка `rec!(…)` и её каталог tests/data в том же коммите.
pub const RECORDS: &[Rec] = &[
    rec!("flash_v1_ethereum_live_2026-12-23_usd", "e4bf398b4617b399a7d080d17405d4f154d40272321f43c0a023dff784ed6a5c"),
    rec!("flash_v1_ethereum_live_2026-12-23_wnative", "1dc8a5222e546477b42512d0adccb7b6205fe3ac3ec58d340e77836bbe8188bd"),
    rec!("flash_v1_ethereum_live_2026-12-23_cycle", "c83f3b2863f31d7b48c05d80930bf9bec782acd8b5d2a35e8d68b8dd1e9eac95"),
    rec!("flash_v1_bsc_live_2026-12-23_usd", "3f202a870c24dc321de9da1e8de6bde63f2ce1caa1c930ba38ff2c932f74fe3a"),
    rec!("flash_v1_bsc_live_2026-12-23_wnative", "21fb0eb9100a68552e956cda799d343409c4fc132c460ee4ab067f32423eb3fb"),
    rec!("flash_v1_bsc_live_2026-12-23_cycle", "afc86cabf14040294b80ed76c92500a4be3860201856ede5f5bee0289c60d773"),
    rec!("flash_v1_bsc_live_2026-12-23_usd_v6", "5f3038bf6e9b090b58ee2b681b34673b20a631e76bf70132c2ba15b9bd7cab6a"),
    rec!("flash_v1_bsc_live_2026-12-23_wnative_v6", "13c722deedf90b34bad5aca06ee36ec2d9996678c65ce6d2e61f2588f7ff36e7"),
    rec!("flash_v1_base_live_2026-12-23_usd", "af4fd3edde409427242a80dbe1caddbd8b733a9187b933ca8416eea471eb4e91"),
    rec!("flash_v1_base_live_2026-12-23_wnative", "9682cc0ec7b529311fa4eb648fa46b8d876bda45d5c87f6921304a2c0e23a9f5"),
    rec!("flash_v1_base_live_2026-12-23_cycle", "7c310117dd4362df1d47b65b3fca9a1c0a8bcf1a1e8ce4ee40a081a96ebe558e"),
];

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
