//! Файл: tests/record_ignore_guard.rs
//! Что делает: сторож снятия `#[ignore = "нет записи…"]` (решение 585 ч. 4, проект newfam §9, критика К8). Таблица
//! «файл теста → префикс папки записи tests/data»: папка записи с этим префиксом есть, а в файле теста осталась метка
//! `ignore = "нет записи` — тест падает с именем файла (запись пришла, а тест на ней не включён). Файл из таблицы
//! пропал — тоже ошибка (строку таблицы убрать вместе с тестом). Тесты, которые ждут не папку, а отдельный файл внутри
//! уже существующей папки (arb_curve_crypto_*), в таблицу не входят: их метка снимается по своему файлу.
//! Таблица — данные теста, не код бота.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: файлы tests/*.rs, src/api/first_run_dex_arb_tests.rs и папки tests/data. Моков нет.

use std::path::Path;

/// Файл теста (от корня проекта) → префикс имени папки записи в tests/data.
const TABLE: &[(&str, &str)] = &[
    // Решение 585 ч. 4 — новые семейства DEX Arbitrum (tools/arbitrum_record/record_newfam.py).
    ("tests/arbitrum_alphix.rs", "arbitrum_alphix_"),
    ("tests/arbitrum_oracle_amm.rs", "arbitrum_oracle_amm_"),
    ("tests/arbitrum_swaap_receipts.rs", "arbitrum_rfq_txs_"),
    ("tests/arbitrum_renegade_receipts.rs", "arbitrum_rfq_txs_"),
    // Существующие наборы Arbitrum под «нет записи» (решения 470–487, 585 ч. 2).
    ("tests/arbitrum_aero_live.rs", "arbitrum_aero_"),
    ("tests/arbitrum_aero_first_fee_live.rs", "arbitrum_aero_"),
    ("tests/arbitrum_balancer_v3_buffer.rs", "arbitrum_bv3_buffer_"),
    ("tests/arbitrum_curve_plain_live.rs", "arbitrum_curve_plain_"),
    ("tests/arbitrum_kyber_elastic_legacy_live.rs", "arbitrum_kyber_elastic_legacy_"),
    ("tests/arbitrum_pancake_stable_live.rs", "arbitrum_pancake_stable_"),
    ("tests/arbitrum_balancer_v2_more_live.rs", "arbitrum_balancer_v2_more_"),
    ("tests/arbitrum_basin_live.rs", "arbitrum_basin_"),
    ("tests/arbitrum_curve_ren_wsteth_live.rs", "arbitrum_curve_ren_wsteth_"),
    ("tests/arbitrum_forks_482_live.rs", "arbitrum_forks_482_"),
    ("tests/arbitrum_forks_482_reg_live.rs", "arbitrum_forks_482_"),
    ("tests/arbitrum_ramses_live.rs", "arbitrum_ramses_"),
    ("tests/arbitrum_shell.rs", "arbitrum_shell_"),
    ("tests/arbitrum_wombat_live.rs", "arbitrum_wombat_"),
    ("tests/arbitrum_zyberswap_v3_live.rs", "arbitrum_zyberswap_v3_"),
    ("src/api/first_run_dex_arb_tests.rs", "first_run_dex_arbitrum"),
];

/// Метка теста, который ждёт запись.
const MARK: &str = "ignore = \"нет записи";

/// Что делает: есть ли в tests/data папка с префиксом. Принимает: корень проекта, префикс. Ошибок нет (нет папки
/// tests/data — паника: проект повреждён).
fn recorded(root: &Path, prefix: &str) -> Option<String> {
    std::fs::read_dir(root.join("tests/data"))
        .expect("tests/data")
        .filter_map(|d| d.ok())
        .filter(|d| d.path().is_dir())
        .filter_map(|d| d.file_name().to_str().map(str::to_string))
        .find(|n| n.starts_with(prefix))
}

#[test]
fn recorded_sets_are_not_ignored() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut errors = Vec::new();
    for (file, prefix) in TABLE {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else {
            errors.push(format!("{file}: файла нет — убери строку из TABLE"));
            continue;
        };
        if let Some(dir) = recorded(root, prefix)
            && text.contains(MARK)
        {
            errors.push(format!(
                "{file}: запись tests/data/{dir} есть, а тест под «нет записи» — сними #[ignore]"
            ));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
