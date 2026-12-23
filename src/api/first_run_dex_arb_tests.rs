//! Файл: api/first_run_dex_arb_tests.rs
//! Что проверяет: решение 585 — строки Arbitrum One справочника «Первый запуск» (config/first_run_dex.json, сеть профиля
//! arb_dex, settings/evm_profiles.rs):
//! 1. сеть строки — сеть профиля; источник — ссылка на официальную документацию или GitHub протокола; иной источник
//!    (factory() пулов GeckoTerminal, DefiLlama) — только с пометкой «требует проверки узлом»; вид есть в коде
//!    (pools/families.rs spec); каждое значение принимает редактор настроек области «DEX id@arbitrum»; дочерние ключи
//!    dex.sub_dex — строки той же сети; сетевых значений площадки (venue_settings) нет;
//! 2. проверка сети вида (pools/kind_chain.rs) видит chainId 42161 у видов с официальной строкой Arbitrum, и только у них;
//! 3. #[ignore] «нет записи»: у каждого адреса строк — непустой код на одном блоке своего узла Arbitrum
//!    (tests/data/first_run_dex_arbitrum/arbitrum.json пишет tools/arbitrum_record/first_run_codes.py; узла нет).
//!
//! Кто вызывает: cargo test (модуль arb_tests в api/first_run_dex.rs).
//! От чего зависит: api/first_run_dex.rs (profiles, Profile, Parameter), settings/{catalog, value, evm_profiles},
//! venues/bsc_dex/pools/{families, kind_chain}. Моков нет: встроенный справочник сборки.

use super::{Parameter, Profile, profiles};
use crate::settings::{catalog, evm_profiles, scope::Scope, value::validate};
use crate::venues::bsc_dex::pools::{families, kind_chain};
use serde_json::Value;

use kind_chain::UNVERIFIED;

#[path = "first_run_dex_verify46_tests.rs"]
mod verify46;

/// Строки сети профиля arb_dex. Паника — справочник повреждён или профиля нет.
fn arbitrum() -> Vec<&'static Profile> {
    let id = evm_profiles::profile("arb_dex").unwrap().evm_chain_id;
    let all = profiles().unwrap_or_else(|_| panic!("справочник DEX повреждён"));
    all.iter().filter(|p| p.chain_id == id).collect()
}

/// Значение строки в виде ввода редактора. Ошибок нет.
fn input(v: &Parameter) -> Value {
    match v {
        Parameter::Text(t) => Value::String(t.clone()),
        Parameter::List(xs) => serde_json::json!(xs),
        Parameter::Bool(flag) => Value::Bool(*flag),
        Parameter::Integer(n) => Value::from(*n),
    }
}

/// Вид строки (dex.kind). Паника — вида нет.
fn kind(p: &Profile) -> &str {
    match p.settings.get("dex.kind") {
        Some(Parameter::Text(k)) => k,
        _ => panic!("{}: нет dex.kind", p.id),
    }
}

#[test]
fn arbitrum_rows_follow_schema_profile_and_official_sources() {
    let net = evm_profiles::profile("arb_dex").unwrap();
    let rows = arbitrum();
    assert!(!rows.is_empty(), "строк Arbitrum нет");
    for p in &rows {
        assert_eq!(p.network, net.chain, "{}", p.id);
        // Официальная документация или GitHub протокола; иной источник (factory() пулов GeckoTerminal, адаптер
        // DefiLlama, Sourcify) — только с пометкой «требует проверки узлом» (по умолчанию не включать).
        let official = !p.source.to_lowercase().contains("defillama")
            && !p.source.contains("api.geckoterminal.com");
        assert!(
            p.source.contains("https://") && (official || p.source.contains(UNVERIFIED)),
            "{}: источник — официальная документация / GitHub протокола или пометка «{UNVERIFIED}»",
            p.id
        );
        assert!(
            families::spec(kind(p)).is_some(),
            "{}: вида {} нет в коде",
            p.id,
            kind(p)
        );
        assert!(
            p.venue_settings.is_empty(),
            "{}: сетевых значений нет",
            p.id
        );
        let scope = Scope::Dex(format!("{}@{}", p.id, p.network));
        for (k, v) in &p.settings {
            let def = catalog::find(k).unwrap_or_else(|| panic!("{} {k}: нет в схеме", p.id));
            validate(def, &scope, &input(v)).unwrap_or_else(|e| panic!("{} {k}: {e}", p.id));
        }
        if let Some(Parameter::List(children)) = p.settings.get("dex.sub_dex") {
            for c in children {
                assert!(
                    rows.iter().any(|r| &r.id == c),
                    "{}: дочернего {c} нет в сети",
                    p.id
                );
            }
        }
    }
    // Критика М3: сеть вида сверена только официальной строкой; строка с пометкой UNVERIFIED сеть не сверяет.
    for p in &rows {
        let verified = rows
            .iter()
            .any(|r| kind(r) == kind(p) && !r.source.contains(UNVERIFIED));
        let listed = kind_chain::chains(&[kind(p)]).contains(&net.evm_chain_id);
        assert_eq!(listed, verified, "{}", p.id);
    }
}

/// Снимок кода адресов 42161 своим узлом Arbitrum (tools/arbitrum_record/first_run_codes.py).
const SNAPSHOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/first_run_dex_arbitrum/arbitrum.json"
);

/// Сторож #[ignore] ниже (критика М2): запись появилась — тест не остаётся выключенным молча.
#[test]
fn arbitrum_code_snapshot_ignore_guard() {
    assert!(
        !std::path::Path::new(SNAPSHOT).exists(),
        "запись {SNAPSHOT} есть — снимите #[ignore] у arbitrum_addresses_have_recorded_code"
    );
}

#[test]
#[ignore = "нет записи: снимок кода адресов своим узлом Arbitrum (tools/arbitrum_record/first_run_codes.py) — узла нет"]
fn arbitrum_addresses_have_recorded_code() {
    let snapshot: Value =
        serde_json::from_str(&std::fs::read_to_string(SNAPSHOT).expect("нет записи")).unwrap();
    assert_eq!(
        snapshot["chain_id"],
        evm_profiles::profile("arb_dex").unwrap().evm_chain_id
    );
    for p in arbitrum() {
        for (k, v) in &p.settings {
            let values = match v {
                Parameter::Text(t) => vec![t],
                Parameter::List(xs) => xs.iter().collect(),
                _ => Vec::new(),
            };
            for text in values
                .into_iter()
                .filter(|t| t.len() == 42 && t.starts_with("0x"))
            {
                assert!(
                    snapshot["contracts"][text.to_ascii_lowercase()]["bytes"]
                        .as_u64()
                        .is_some_and(|size| size > 0),
                    "{} / {k}: нет кода адреса {text}",
                    p.id
                );
            }
        }
    }
}

/// Отложенные рынки в справочник не внесены (перенесено из first_run_dex.rs — предел размера, решение 585).
#[test]
fn deferred_markets_are_absent_from_the_first_run_network() {
    let rows = profiles().unwrap_or_else(|e| panic!("{}", e.1));
    for (chain, id) in [
        (1, "basin-wells-ethereum"),
        (8453, "pinto-exchange-base"),
        (1, "wombat-exchange"),
        (1, "wombat-volatile-ethereum"),
    ] {
        assert!(
            !rows.iter().any(|p| p.chain_id == chain && p.id == id),
            "{chain}/{id}"
        );
    }
    assert!(
        rows.iter()
            .any(|p| p.chain_id == 8453 && p.id == "wombat-exchange")
    );
}
