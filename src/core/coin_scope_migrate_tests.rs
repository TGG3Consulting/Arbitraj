//! Файл: core/coin_scope_migrate_tests.rs
//! Что делает: тесты плана переноса решения 211 (core/coin_scope_migrate.rs plan) — вынесены из файла модуля
//! (решение 537: файл модуля ≤ 200 строк). Кто вызывает: cargo test. От чего зависит: coin_scope_migrate.rs.

use super::*;

fn a(n: u8) -> Address {
    Address::repeat_byte(n)
}

#[test]
fn plan_moves_only_unambiguous() {
    let mut by: BTreeMap<String, BTreeSet<Address>> = BTreeMap::new();
    by.entry("CAKE".into()).or_default().insert(a(1));
    by.entry("NMT".into()).or_default().insert(a(2));
    by.entry("NETMIND".into()).or_default().insert(a(2));
    by.entry("BOMB".into()).or_default().extend([a(3), a(4)]);
    let addr_id = format!("{:#x}", a(9));
    let old: BTreeSet<String> = ["CAKE", "NETMIND", "BOMB", "GONE", addr_id.as_str()]
        .into_iter()
        .map(String::from)
        .collect();
    let p = plan(&old, &by);
    assert_eq!(
        p.moves,
        vec![("CAKE".into(), a(1)), ("NETMIND".into(), a(2))]
    );
    assert_eq!(p.ambiguous, vec![("BOMB".into(), vec![a(3), a(4)])]);
    assert_eq!(p.unknown, vec!["GONE".to_string()]);
    // Повтор: после переноса старых id нет — план пустой (id адреса не трогается).
    let again: BTreeSet<String> = [addr_id].into_iter().collect();
    assert_eq!(plan(&again, &by), Plan::default());
}
