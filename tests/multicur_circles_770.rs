//! Файл: tests/multicur_circles_770.rs
//! Что делает: решение 770 не трогает круги DEX ↔ DEX (К19): подписи методов контракта dex_cycle*, cycle*, dex_convert* — те же,
//! что до решения. Прежние подписи сняты из src/gateway/contract.rs коммита 4128f5d27: tests/data/multicur_770/circle_contract.txt.
//! Кто вызывает: cargo test.
//! От чего зависит: guard_770_common (чтение исходников). Моков нет.
//! Настройки: нет.

mod guard_770_common;

use guard_770_common::{code, root};

/// Подписи методов кругов по порядку в файле: от `fn` до тела, пробелы сжаты.
fn signatures(text: &str) -> Vec<String> {
    let all = code(text).iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    all.match_indices("fn ")
        .map(|(i, _)| &all[i..])
        .filter(|s| ["dex_cycle", "cycle", "dex_convert"].iter().any(|n| s[3..].starts_with(n)))
        .map(|s| s[..s.find(['{', ';']).expect("тело или конец подписи")].split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn circle_contract_untouched() {
    let read = |p: &str| std::fs::read_to_string(root().join(p)).unwrap();
    let was = read("tests/data/multicur_770/circle_contract.txt");
    assert_eq!(was.lines().count(), 9);
    assert_eq!(signatures(&read("src/gateway/contract.rs")), was.lines().collect::<Vec<_>>());
}
