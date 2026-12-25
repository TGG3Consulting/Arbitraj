//! Файл: tests/return_wait_guard_681.rs
//! Что делает: сторож исходников решения 681 — порядок, от которого зависят деньги и который не видно по одному тесту:
//! - признак «возврат готовится» снят прямо перед запросом вывода: между ними нет ни одного await и выхода по «?»;
//! - признак живёт только в памяти, имён бирж в его файле нет, ставит его только перевод;
//! - «исход неизвестен» разбирается раньше повторного выбора, а состоявшийся перегон снимает отметку повтора;
//! - перевод создаёт счётчик попыток в каждом входе, и повторный выбор спрашивает его, а не текст ошибки.
//!
//! Кто вызывает: cargo test. От чего зависит: исходники src/core (читает как текст).

use std::path::Path;

/// Исходник без комментариев.
fn code(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core").join(name);
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{name}: {e}"));
    text.lines().map(|l| l.split("//").next().unwrap_or_default()).collect::<Vec<_>>().join("\n")
}

/// Файлы верхнего уровня src/core, где встречается текст.
fn users(what: &str) -> Vec<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core");
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".rs") && !n.ends_with("_tests.rs"))
        .filter(|n| code(n).contains(what))
        .collect();
    out.sort();
    out
}

fn at(s: &str, what: &str) -> usize {
    assert_eq!(s.matches(what).count(), 1, "«{what}» — ровно одно место");
    s.find(what).unwrap()
}

#[test]
fn nothing_waits_between_the_flag_and_the_withdrawal() {
    let s = code("transfers.rs");
    let ask = at(&s, "tries.ask();");
    let first = at(&s, "gw_from.withdraw_with_network(");
    let second = at(&s, "gw_from.withdraw(");
    assert!(ask < first && first < second);
    let gap = &s[ask..first];
    assert!(!gap.contains(".await") && !gap.contains('?'), "{gap}");
    // Между двумя видами одного запроса — только await первого.
    assert_eq!(s[first..second].matches(".await").count(), 1);
    let failed = at(&s, "tries.failed(e);");
    assert!(second < failed && failed < s[second..].find("match result").unwrap() + second);
    assert!(at(&s, "tries.next();") < ask);
    assert_eq!(s.matches("let mut tries = Tries::default();").count(), 3);
    // Ожидание чистого счёта и сверка маршрута — до снятия признака.
    for x in ["withdraw_limit::take_fresh(", "policy.allows("] {
        assert!(at(&s, x) < ask, "{x}");
    }
}

#[test]
fn the_flag_is_memory_only_and_has_one_owner() {
    let s = code("return_prep.rs");
    for x in ["persist", "serde", "save", "journal", ".await", "async "] {
        assert!(!s.contains(x), "return_prep.rs: {x}");
    }
    for file in ["return_prep.rs", "return_again.rs"] {
        let text = code(file).to_lowercase();
        for x in ["mexc", "gate\"", "bingx", "binance", "bsc_dex"] {
            assert!(!text.contains(x), "{file}: имя площадки {x}");
        }
    }
    assert_eq!(users("tries.prepare("), ["transfers.rs"]);
    assert_eq!(users("return_again::trip("), ["relay.rs"]);
    assert_eq!(users("return_again::unsent("), ["transfers.rs"]);
    assert!(users("return_prep::waiting(").contains(&"remain_others.rs".to_string()));
}

#[test]
fn unknown_outcome_is_checked_before_the_second_choice() {
    let s = code("relay.rs");
    let unknown = at(&s, "Err(e) if e.outcome_unknown() =>");
    let again = at(&s, "return_again::allowed(");
    assert!(unknown < again && again < at(&s, "relay_here::transfer_failed("));
    let (end, charge) = (at(&s, "trip.end()"), at(&s, "deal_gas::charge("));
    assert!(at(&s, "return_again::trip(") < end && end < charge);
    let tight: String = s.split_whitespace().collect();
    assert!(tight.contains("deal.relays+=1;deal.reselected=false;"), "перегон состоялся — отметка снята");
}
