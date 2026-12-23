//! Файл: tests/record_ignore_guard.rs
//! Что делает: сторож снятия `#[ignore = "нет записи…"]` (решение 585 ч. 4, критика проекта К8 и реализации п. 4).
//! Таблица — по ИМЕНИ теста: (файл, функция, запись, условие). Условие записи: файл/папка есть (Exists); файл содержит
//! поле (Contains — запись нужного вида в уже существующей папке: tweak, tweak_v1); есть папка набора новее даты
//! (NewerThan — метка по факту прежних записей, например TWAMM Ekubo). Ошибки сторожа:
//! 1. условие выполнено, а у функции осталась метка #[ignore] — «запись пришла, сними метку (или обнови причину)»;
//! 2. функция с меткой «нет записи» есть в тестах, а строки таблицы для неё нет — «добавь строку» (охраняется каждый);
//! 3. строка таблицы указывает на файл или функцию, которых нет.
//!
//! Запись: «префикс*/файл» — последние папки tests/data с префиксом; «папка/файл» — точный путь; «…/» — папка.
//! Таблица — данные теста, не код бота.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: файлы tests/*.rs, src/api/first_run_dex_arb_tests.rs и папки tests/data. Моков нет.

use std::path::{Path, PathBuf};

/// Условие «запись пришла».
#[derive(Clone, Copy)]
enum Need {
    Exists,
    Contains(&'static str),
    NewerThan(&'static str),
}

/// (файл теста, функция, запись, условие).
const TABLE: &[(&str, &str, &str, Need)] = &[
    ("tests/arbitrum_modules_sim.rs", "swap_success_on_record", "arbitrum_modules_sim_*/sim.json", Need::Contains("\"swap_ok\": true")),
    ("src/api/first_run_dex_arb_tests.rs", "arbitrum_addresses_have_recorded_code", "first_run_dex_arbitrum/arbitrum.json", Need::Exists),
    ("tests/arb_curve_crypto_tweak_list_live.rs", "tricrypto_v1_tweak_model_on_record", "arbitrum_curve_crypto_*/tricrypto_v1.json", Need::Contains("tweak_v1")),
    ("tests/arb_curve_crypto_tweak_list_live.rs", "crypto2_v1_tweak_model_on_record", "arbitrum_curve_crypto_*/crypto2_v1.json", Need::Contains("tweak_v1")),
    ("tests/arb_curve_crypto_tweak_live.rs", "twocrypto_tweak_model_on_record", "arbitrum_curve_crypto_*/twocrypto.json", Need::Contains("exchange_sim")),
    ("tests/arb_curve_crypto_tweak_live.rs", "tricrypto_tweak_model_on_record", "arbitrum_curve_crypto_*/tricrypto.json", Need::Contains("exchange_sim")),
    ("tests/arb_curve_crypto_tweak_v1_live.rs", "crypto_v1_tweak_model_on_record", "arbitrum_curve_crypto_*/crypto_v1.json", Need::Contains("tweak_v1")),
    ("tests/arb_curve_crypto_v1_live.rs", "crypto2_v1_matches_get_dy", "arbitrum_curve_crypto_*/crypto2_v1.json", Need::Exists),
    ("tests/arbitrum_aero_first_fee_live.rs", "first_fee_port_equals_hook_fee_next_block", "arbitrum_aero_*/", Need::Exists),
    ("tests/arbitrum_aero_first_fee_live.rs", "metaquoter_equals_virtual_and_total_fee", "arbitrum_aero_*/", Need::Exists),
    ("tests/arbitrum_aero_live.rs", "basic_math_equals_pool_get_amount_out", "arbitrum_aero_*/", Need::Exists),
    ("tests/arbitrum_aero_live.rs", "cl_pools_use_official_hook", "arbitrum_aero_*/", Need::Exists),
    ("tests/arbitrum_alphix.rs", "key_id_and_hook_flags_match_record", "arbitrum_alphix_*/key.json", Need::Exists),
    ("tests/arbitrum_alphix.rs", "quoter_ladder_grows_with_input", "arbitrum_alphix_*/key.json", Need::Exists),
    ("tests/arbitrum_balancer_v2_more_live.rs", "calls_and_math_equal_query_batch_swap", "arbitrum_balancer_v2_more_*/", Need::Exists),
    ("tests/arbitrum_balancer_v2_more_live.rs", "liquidity_by_type", "arbitrum_balancer_v2_more_*/", Need::Exists),
    ("tests/arbitrum_balancer_v2_more_live.rs", "linear_targets_ordered", "arbitrum_balancer_v2_more_*/", Need::Exists),
    ("tests/arbitrum_balancer_v3_buffer.rs", "buffer_quote_matches_batch_router", "arbitrum_bv3_buffer_*/", Need::Exists),
    ("tests/arbitrum_books_clober.rs", "clober_math_equals_get_expected_amount", "arbitrum_books_clober_*/book.json", Need::Exists),
    ("tests/arbitrum_books_lighter.rs", "lighter_orders_are_lot_exact_and_fill_grows", "arbitrum_books_lighter_*/book.json", Need::Exists),
    ("tests/arbitrum_books_mangrove.rs", "mangrove_math_equals_reader_simulation", "arbitrum_books_mangrove_*/book.json", Need::Exists),
    ("tests/arbitrum_books_sim.rs", "module_output_equals_bot_math", "arbitrum_books_sim_*/sim.json", Need::Contains("\"swap_ok\": true")),
    ("tests/arbitrum_basin_live.rs", "basin_wells_match_node", "arbitrum_basin_*/", Need::Exists),
    ("tests/arbitrum_curve_plain_live.rs", "math_equals_get_dy", "arbitrum_curve_plain_*/", Need::Exists),
    ("tests/arbitrum_curve_plain_live.rs", "model_revert_equals_pool_revert", "arbitrum_curve_plain_*/", Need::Exists),
    ("tests/arbitrum_curve_plain_live.rs", "a_precise_matches_ramp", "arbitrum_curve_plain_*/", Need::Exists),
    ("tests/arbitrum_curve_plain_live.rs", "exchange_selector_in_code", "arbitrum_curve_plain_*/", Need::Exists),
    ("tests/arbitrum_curve_ren_wsteth_live.rs", "rates_match_sources", "arbitrum_curve_ren_wsteth_*/", Need::Exists),
    ("tests/arbitrum_curve_ren_wsteth_live.rs", "get_dy_matches", "arbitrum_curve_ren_wsteth_*/", Need::Exists),
    ("tests/arbitrum_curve_ren_wsteth_live.rs", "exchange_sim_matches", "arbitrum_curve_ren_wsteth_*/", Need::Exists),
    ("tests/arbitrum_curve_ren_wsteth_live.rs", "a_precise_matches_ramp", "arbitrum_curve_ren_wsteth_*/", Need::Exists),
    ("tests/arbitrum_curve_ren_wsteth_live.rs", "selectors_in_code", "arbitrum_curve_ren_wsteth_*/", Need::Exists),
    ("tests/arbitrum_forks_482_live.rs", "v2_forks_math_equals_router_and_pair", "arbitrum_forks_482_*/", Need::Exists),
    ("tests/arbitrum_forks_482_live.rs", "v3_forks_ticks_and_math_equal_quoters", "arbitrum_forks_482_*/", Need::Exists),
    ("tests/arbitrum_forks_482_live.rs", "zyber_stable_math_equals_calculate_swap", "arbitrum_zyber_stable_*/pools.json", Need::Exists),
    ("tests/arbitrum_forks_482_reg_live.rs", "swapline_get_all_lb_pairs_finds_every_pair", "arbitrum_forks_482_*/reg.json", Need::Exists),
    ("tests/arbitrum_forks_482_reg_live.rs", "metric_enumeration_and_verify", "arbitrum_forks_482_*/reg.json", Need::Exists),
    ("tests/arbitrum_forks_482_reg_live.rs", "created_logs_give_enumerated_pools", "arbitrum_forks_482_*/reg.json", Need::Exists),
    ("tests/arbitrum_kyber_elastic_legacy_live.rs", "ticks_by_chunks_match_whole", "arbitrum_kyber_elastic_legacy_*/", Need::Exists),
    ("tests/arbitrum_kyber_elastic_legacy_live.rs", "legacy_factory_confirms_pool", "arbitrum_kyber_elastic_legacy_*/", Need::Exists),
    ("tests/arbitrum_kyber_elastic_legacy_live.rs", "legacy_math_matches_quoter", "arbitrum_kyber_elastic_legacy_*/", Need::Exists),
    ("tests/arbitrum_oracle_amm.rs", "nabla_freshness_and_ladder", "arbitrum_oracle_amm_*/", Need::Exists),
    ("tests/arbitrum_oracle_amm.rs", "brownfi_feeds_and_freshness", "arbitrum_oracle_amm_*/", Need::Exists),
    ("tests/arbitrum_pancake_stable_live.rs", "calldata_is_bot_abi", "arbitrum_pancake_stable_*/", Need::Exists),
    ("tests/arbitrum_pancake_stable_live.rs", "registry_and_code", "arbitrum_pancake_stable_*/", Need::Exists),
    ("tests/arbitrum_pancake_stable_live.rs", "math_matches_get_dy", "arbitrum_pancake_stable_*/", Need::Exists),
    ("tests/arbitrum_pancake_stable_live.rs", "token_exchange_decodes", "arbitrum_pancake_stable_*/", Need::Exists),
    ("tests/arbitrum_ramses_live.rs", "cl_math_equals_pool_swap", "arbitrum_ramses_*/", Need::Exists),
    ("tests/arbitrum_ramses_live.rs", "legacy_math_equals_get_amount_out", "arbitrum_ramses_*/", Need::Exists),
    ("tests/arbitrum_ramses_live.rs", "registries_match", "arbitrum_ramses_*/", Need::Exists),
    ("tests/arbitrum_ramses_live.rs", "logs_decode", "arbitrum_ramses_*/", Need::Exists),
    ("tests/arbitrum_shell.rs", "recorded_quotes_match_implementation", "arbitrum_shell_*/", Need::Exists),
    ("tests/arbitrum_wombat_live.rs", "wombat_state_quote_and_swap_match_node", "arbitrum_wombat_*/", Need::Exists),
    ("tests/arbitrum_zyberswap_v3_live.rs", "pools_from_factory", "arbitrum_zyberswap_v3_*/", Need::Exists),
    ("tests/arbitrum_zyberswap_v3_live.rs", "fee_without_block_volume_equals_get_fee", "arbitrum_zyberswap_v3_*/", Need::Exists),
    ("tests/arbitrum_zyberswap_v3_live.rs", "swap_with_bot_fee_equals_pool", "arbitrum_zyberswap_v3_*/", Need::Exists),
    ("tests/arbitrum_zyberswap_v3_live.rs", "next_block_same_or_next_second", "arbitrum_zyberswap_v3_*/", Need::Exists),
    ("tests/balances_skip.rs", "live_record", "balances_skip/record.json", Need::Exists),
    ("tests/bsc_dex_best_of.rs", "recorded_kyber_routes_vs_own_same_block", "kyber_routes/", Need::Exists),
    ("tests/bsc_dex_curve_family.rs", "ellipsis_math_matches_live_get_dy", "ellipsis/responses.json", Need::Exists),
    ("tests/bsc_dex_cycle_trade.rs", "fact_from_recorded_cycle_receipt", "cycle_exec_2026-11/receipt.json", Need::Exists),
    ("tests/bsc_dex_inf_stable.rs", "ng_math_matches_live_get_dy", "infinity_stable/responses.json", Need::Exists),
    ("tests/bsc_dex_pmm_ladder.rs", "live_ladder_exact_at_points", "woofi/ladder.json", Need::Exists),
    ("tests/bsc_dex_solidly_v1_family.rs", "thena_v1_math_matches_live_get_amount_out", "thena_v1/responses.json", Need::Exists),
    ("tests/bsc_dex_stable_families.rs", "pancake_math_matches_live_get_dy", "pancake_stable/responses.json", Need::Exists),
    ("tests/bsc_dex_stable_families.rs", "lista_math_matches_live_get_dy", "lista_stable/responses.json", Need::Exists),
    ("tests/bybit_real_data.rs", "coin_info_live", "bybit_private/coin_info.json", Need::Exists),
    ("tests/bybit_real_data.rs", "account_live", "bybit_private/", Need::Exists),
    ("tests/bybit_real_data.rs", "order_and_private_stream_live", "bybit_private/", Need::Exists),
    ("tests/precheck_withdraw_any_514.rs", "recorded_bingx_unfinished_deposit_is_hold", "bingx_2026-12-08/deposit_hisrec.json", Need::Exists),
    ("tests/arbitrum_ekubo_more_live.rs", "twamm_math_equals_router_quote", "arbitrum_ekubo_*/twamm_pools.json", Need::NewerThan("2026-11-21")),
];

/// Метка теста, который ждёт запись.
const MARK: &str = "ignore = \"нет записи";

/// Что делает: пути записи по шаблону (см. шапку) с именем папки набора. Ошибок нет (нет tests/data — паника).
fn resolve(root: &Path, pattern: &str) -> Vec<(String, PathBuf)> {
    let data = root.join("tests/data");
    let Some((prefix, rest)) = pattern.split_once('*') else {
        let p = data.join(pattern);
        return if p.exists() { vec![(pattern.to_string(), p)] } else { Vec::new() };
    };
    let file = rest.trim_start_matches('/');
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(&data)
        .expect("tests/data")
        .filter_map(|d| d.ok())
        .filter_map(|d| d.file_name().to_str().map(|n| (n.to_string(), d.path())))
        .filter(|(n, p)| n.starts_with(prefix) && p.is_dir())
        .map(|(n, p)| (n, if file.is_empty() { p } else { p.join(file) }))
        .filter(|(_, p)| p.exists())
        .collect();
    out.sort();
    out
}

/// Что делает: выполнено ли условие на найденных записях. Ошибок нет.
fn met(found: &[(String, PathBuf)], prefix: &str, need: Need) -> bool {
    match need {
        Need::Exists => !found.is_empty(),
        Need::Contains(s) => found.iter().any(|(_, p)| std::fs::read_to_string(p).is_ok_and(|t| t.contains(s))),
        Need::NewerThan(d) => found.iter().any(|(n, _)| n.strip_prefix(prefix).is_some_and(|x| x > d)),
    }
}

/// Что делает: функции файла с меткой «нет записи» (имя функции после блока атрибутов). Ошибок нет.
fn marked(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, _) in text.match_indices(MARK) {
        let tail = &text[i..];
        if let Some(j) = tail.find("fn ") {
            let name: String = tail[j + 3..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            out.push(name);
        }
    }
    out
}

/// Что делает: стоит ли у функции метка #[ignore] (любой текст). Ошибок нет.
fn ignored(text: &str, name: &str) -> bool {
    let Some(at) = text.find(&format!("fn {name}(")) else { return false };
    let head = &text[..at];
    let start = head.rfind("\n}").or_else(|| head.rfind(";\n")).unwrap_or(0);
    head[start..].contains("#[ignore")
}

#[test]
fn every_marked_test_is_guarded_by_name() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut errors = Vec::new();
    for (file, name, pattern, need) in TABLE {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else {
            errors.push(format!("{file}: файла нет — убери строки из TABLE"));
            continue;
        };
        if !text.contains(&format!("fn {name}(")) {
            errors.push(format!("{file}::{name}: функции нет — поправь строку TABLE"));
            continue;
        }
        let found = resolve(root, pattern);
        let prefix = pattern.split_once('*').map(|(p, _)| p).unwrap_or("");
        if met(&found, prefix, *need) && ignored(&text, name) {
            errors.push(format!("{file}::{name}: запись {pattern} есть — сними #[ignore] (или обнови причину и строку TABLE)"));
        }
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(root.join("tests"))
        .expect("tests")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "rs") && !p.ends_with("record_ignore_guard.rs"))
        .collect();
    files.push(root.join("src/api/first_run_dex_arb_tests.rs"));
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        for name in marked(&text) {
            if !TABLE.iter().any(|(f, n, ..)| *f == rel && *n == name) {
                errors.push(format!("{rel}::{name}: метка «нет записи» без строки в TABLE — добавь"));
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
