//! Файл: tests/settings_cycle_cash_profile.rs
//! Что проверяет: аудит f9c83908, п. 10 — профиль расчётного USDT цикла (dex_dex.bridged_usdt, settings/cycle_cash.rs
//! parse) на значении справочника первого запуска (config/first_run_dex.json, Base): прежняя строка из 5 слов — режим
//! моста без знаков; с шестым словом — знаки профиля; 3–4 слова — свой токен (связка моста не задана); chainId
//! профиля ≠ dex.evm_chain_id площадки и лишние слова — ошибка.
//! От чего зависит: settings/cycle_cash.rs, config/first_run_dex.json.

use arb::settings::cycle_cash::{KEY, parse};
use serde_json::Value;

/// Значение dex_dex.bridged_usdt из справочника и его сеть.
fn recorded() -> (String, u64) {
    let dir: Value = serde_json::from_str(include_str!("../config/first_run_dex.json")).unwrap();
    let row = dir
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["venue_settings"][KEY].is_string())
        .unwrap();
    (
        row["venue_settings"][KEY].as_str().unwrap().to_string(),
        row["chain_id"].as_u64().unwrap(),
    )
}

#[test]
fn bridged_and_own_token_profiles() {
    let (raw, chain) = recorded();
    let words: Vec<&str> = raw.split_whitespace().collect();
    assert_eq!(words.len(), 5);
    let p = parse(Some(&raw), "base_dex", Some(chain)).unwrap().unwrap();
    assert!(p.bridged());
    assert_eq!(p.decimals, None);
    assert_eq!(
        p.remote,
        words[2].parse::<alloy_primitives::Address>().unwrap()
    );
    let with = format!("{raw} 6");
    let p6 = parse(Some(&with), "base_dex", Some(chain))
        .unwrap()
        .unwrap();
    assert_eq!((p6.decimals, p6.bridged()), (Some(6), true));
    let own = format!("{} {} {}", words[0], words[1], words[4]);
    let o = parse(Some(&own), "base_dex", Some(chain)).unwrap().unwrap();
    assert!(!o.bridged());
    assert_eq!((o.token, o.runtime), (p.token, p.runtime));
    assert!(parse(Some(&raw), "base_dex", Some(chain + 1)).is_err());
    assert!(parse(Some(&format!("{with} 6")), "base_dex", Some(chain)).is_err());
    assert_eq!(parse(Some("  "), "base_dex", Some(chain)).unwrap(), None);
}
