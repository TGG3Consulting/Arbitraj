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

/// Записи живой симуляции заёмщика по сетям (исполнитель v5, _v6 — v6, _v7 — v7; usd и wnative — пустой круг, cycle —
/// круг через два пула, cycle_v4 и cycle_inf — второй пул нативный Uniswap V4 / Infinity, cycle_tip — с чаевыми внутри
/// займа). Не вшита v6 в Ethereum и Base — приёмки исполнителя v6 там нет (суд 23.12). Arbitrum и v7 в Base — суд 24.12.
/// Снятые, но не проверенные судьёй и критиком записи лежат в tests/data и сюда не входят (их сверяет records_tests.rs).
/// Новая запись — одна строка `rec!(…)` и её каталог tests/data в том же коммите.
pub const RECORDS: &[Rec] = &[
    rec!("flash_v1_ethereum_live_2026-12-23_usd", "e4bf398b4617b399a7d080d17405d4f154d40272321f43c0a023dff784ed6a5c"),
    rec!("flash_v1_ethereum_live_2026-12-23_wnative", "1dc8a5222e546477b42512d0adccb7b6205fe3ac3ec58d340e77836bbe8188bd"),
    rec!("flash_v1_ethereum_live_2026-12-23_cycle", "c83f3b2863f31d7b48c05d80930bf9bec782acd8b5d2a35e8d68b8dd1e9eac95"),
    rec!("flash_v1_ethereum_live_2026-12-23_usd_v7", "8fd19e16d99d6fb061b13b895eb59a2804055592250375048645efa59adf3e41"),
    rec!("flash_v1_ethereum_live_2026-12-23_wnative_v7", "fa0f882350f1365e91f2a653bef86dc977bf1d3a209f5f25d1cc898158ed54b0"),
    rec!("flash_v1_ethereum_live_2026-12-23_cycle_v7", "32a5f0c35b2548594476b51518f4cda3ddf6c8738051935bf2762f9fc71cde3b"),
    rec!("flash_v1_ethereum_live_2026-12-23_cycle_v4_v7", "a19af08b01c629a433f9fb61c0e048c82f6961ee2ea1c919393836c48567e672"),
    rec!("flash_v1_ethereum_live_2026-12-23_cycle_tip_v7", "abecc2b2a37ee6d2352d34df478c9e6f3f515b70fb679ef7f565f6228e4652ca"),
    rec!("flash_v1_bsc_live_2026-12-23_usd", "3f202a870c24dc321de9da1e8de6bde63f2ce1caa1c930ba38ff2c932f74fe3a"),
    rec!("flash_v1_bsc_live_2026-12-23_wnative", "21fb0eb9100a68552e956cda799d343409c4fc132c460ee4ab067f32423eb3fb"),
    rec!("flash_v1_bsc_live_2026-12-23_cycle", "afc86cabf14040294b80ed76c92500a4be3860201856ede5f5bee0289c60d773"),
    rec!("flash_v1_bsc_live_2026-12-23_usd_v6", "5f3038bf6e9b090b58ee2b681b34673b20a631e76bf70132c2ba15b9bd7cab6a"),
    rec!("flash_v1_bsc_live_2026-12-23_wnative_v6", "13c722deedf90b34bad5aca06ee36ec2d9996678c65ce6d2e61f2588f7ff36e7"),
    rec!("flash_v1_bsc_live_2026-12-23_usd_v7", "9b77036b8bd0908cb3196de87d583bcb9c0f0f3b6902fc2910b0eb500202aa37"),
    rec!("flash_v1_bsc_live_2026-12-23_wnative_v7", "145fb94d206b081e8a80376cfef95f089fc3b4a1a209bd9a1eb990a29d235c20"),
    rec!("flash_v1_bsc_live_2026-12-23_cycle_v7", "73653fb5613e6e5560d26af6043e1fd4dc119cdaf3bf31975d97552638bd55a1"),
    rec!("flash_v1_bsc_live_2026-12-23_cycle_v4_v7", "b519ab81ab0c96100762cf7289768e0c0ba856c963fb41ca0b93dd75dc565d7b"),
    rec!("flash_v1_bsc_live_2026-12-23_cycle_tip_v7", "d4bb15ef750a72f2f564ae896c257bd701a32d54ccdc924b7a5b957f7f6a0d02"),
    rec!("flash_v1_bsc_live_2026-12-23_cycle_inf_v7", "cd0db6c8cf66ddccafe15ff0605840bfdf0982b3c934c78827a15705669bfa54"),
    rec!("flash_v1_base_live_2026-12-23_usd", "af4fd3edde409427242a80dbe1caddbd8b733a9187b933ca8416eea471eb4e91"),
    rec!("flash_v1_base_live_2026-12-23_wnative", "9682cc0ec7b529311fa4eb648fa46b8d876bda45d5c87f6921304a2c0e23a9f5"),
    rec!("flash_v1_base_live_2026-12-23_cycle", "7c310117dd4362df1d47b65b3fca9a1c0a8bcf1a1e8ce4ee40a081a96ebe558e"),
    rec!("flash_v1_base_live_2026-12-23_usd_v7", "26322dc80da4e106fac428aa681d138aeed3379cab6e6598ea22ca5cdb0bd9c1"),
    rec!("flash_v1_base_live_2026-12-23_wnative_v7", "4d296ff4823f0f2600defb02b5721b4b5ff2a75b8727abd015ceeb9b37dd877a"),
    rec!("flash_v1_base_live_2026-12-23_cycle_v7", "98127efe95661bf337faf52688958e7262f94a61248f5d5adc1f60d49ca6e4a5"),
    rec!("flash_v1_base_live_2026-12-23_cycle_v4_v7", "7471153bd07551838958826b38157e98148dceee6d88d5e96c4cc2a81f4ea08b"),
    rec!("flash_v1_base_live_2026-12-23_cycle_tip_v7", "18486d956c60218188a2d788aa4acdc2d0cfc01d32ba8eee359fee24ce805e01"),
    rec!("flash_v1_arbitrum_live_2026-12-23_usd", "85f3055ba726b60d0974362c3cfe12d82dbcd79eaac22060b50cfce1ae8358ad"),
    rec!("flash_v1_arbitrum_live_2026-12-23_wnative", "4b6ab99f4b0b5d29698fca482460429fb55f41b1753911ebfa0318505d046e6d"),
    rec!("flash_v1_arbitrum_live_2026-12-23_cycle", "929ff3fa4fd72b4fea087291a5afea989f9215a2f19ef09023f982f256c7a6a7"),
    rec!("flash_v1_arbitrum_live_2026-12-23_usd_v6", "5c159fc2dd0efd9da78d0dc6a57c34e725d557a5b6b20f8246622a1f4d973c90"),
    rec!("flash_v1_arbitrum_live_2026-12-23_wnative_v6", "81feef493c69fe0d47e2a15c574a53b8cf1e10c9307db6f562f4c245161265d8"),
    rec!("flash_v1_arbitrum_live_2026-12-23_cycle_v6", "66ee20cc4f5933f32f4a6eb18affceed8e1e8d1b3d7c3ad2e5e9f2070ae57957"),
    rec!("flash_v1_arbitrum_live_2026-12-23_usd_v7", "10d85d0e8605ae75a17bc1f856ada9502d096aff8b951f65989ac1b0c52022db"),
    rec!("flash_v1_arbitrum_live_2026-12-23_wnative_v7", "a94d94045bcdff213b22d36ace26d753959f33265ed8bbdc072fec785f483315"),
    rec!("flash_v1_arbitrum_live_2026-12-24_cycle_v7", "e4892e2a263e0a73f1011355c1521c63b218ef68bd1fcf85557d226e31c804b5"),
    rec!("flash_v1_arbitrum_live_2026-12-24_cycle_v4_v7", "c345d12e635ad73895d98a9df669217a46ecb6a926201c9ca70dd7ab3b645d12"),
    rec!("flash_v1_arbitrum_live_2026-12-23_cycle_tip_v7", "e4e8dd034e0a4a8611223e5744ce93d3dffb7850223e779cf70fd94ef122814a"),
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
