//! Файл: tests/money_sums_guard_770.rs
//! Что делает: сторож решения 770 (раздел 4.3 проекта) — суммы разных валют нигде не складываются напрямую. Цена исполнения и котировки
//! (`.avg_price`) — в валюте пары, учёт сделки (`.invested`, `.proceeds`, `.spent`) — в валюте сети. Поэтому каждое чтение цены и каждая запись
//! в учёт в рабочем коде src (и `deal_book::spend(` — главная запись затрат, и чтение комиссии `.fee_in(` — критик П8.1) — строка tests/data/multicur_770/money_sums.txt: файл, функция, сколько чтений, сколько записей, класс и причина:
//! - «в D» — переводит здесь или получает переведённое; «сырое» — в валюте пары, с её же правилами; «текст» — рядом валюта;
//! - «котировка» — цена от двери ask.rs, она уже в валюте расчёта; «круг» — DEX ↔ DEX, без K; «не сумма» — не деньги сделки.
//!
//! Новое место без строки, лишняя строка или другое число — красный. Факт сделки переводит только deal_cash.rs: вне его и мест со строкой «в D»
//! перевода нет. src/venues не проверяется: адаптер отдаёт цену пары, какой её назвала площадка.
//! Кто вызывает: cargo test. От чего зависит: guard_770_common (чтение исходников), список. Моков нет.
//! Настройки: нет.

mod guard_770_common;

use std::collections::BTreeMap;

use guard_770_common::{check_reading, code, root, sources};

const LIST: &str = "tests/data/multicur_770/money_sums.txt";
const CLASSES: [&str; 6] = ["в D: ", "сырое: ", "текст: ", "котировка: ", "круг: ", "не сумма: "];

/// Записи в поле учёта: `.invested =`, `+=`, `-=`, `*=`; сравнения — нет.
fn writes(line: &str) -> usize {
    [".invested", ".proceeds", ".spent"]
        .iter()
        .flat_map(|f| line.match_indices(f).map(move |(i, _)| &line[i + f.len()..]))
        .filter(|rest| {
            let t = rest.trim_start();
            let t = t.strip_prefix(['+', '-', '*']).unwrap_or(t);
            t.strip_prefix('=').is_some_and(|x| !x.starts_with('=')) && !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')
        })
        .count()
        + line.matches("deal_book::spend(").count()
}

/// Функция → (чтений цены, записей в учёт).
fn found(text: &str) -> BTreeMap<String, (usize, usize)> {
    let mut out: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for line in code(text) {
        let (r, w) = (line.text.matches(".avg_price").count() + line.text.matches(".fee_in(").count(), writes(&line.text));
        if r + w > 0 {
            let x = out.entry(line.function).or_default();
            (x.0, x.1) = (x.0 + r, x.1 + w);
        }
    }
    out
}

#[test]
fn every_money_sum_has_a_reason() {
    let mut want = BTreeMap::new();
    for line in std::fs::read_to_string(root().join(LIST)).unwrap().lines().filter(|l| !l.trim().is_empty()) {
        let x: Vec<&str> = line.split(" | ").collect();
        let [file, function, r, w, why] = x[..] else { panic!("{LIST}: строка не из пяти частей: {line}") };
        let class = CLASSES.iter().find(|c| why.starts_with(**c)).unwrap_or_else(|| panic!("{LIST}: нет класса: {line}"));
        assert!(why.len() > class.len(), "{LIST}: нет причины: {line}");
        let n: usize = w.parse().unwrap();
        assert!(n == 0 || ["в D: ", "круг: ", "не сумма: "].contains(class), "{LIST}: в учёт пишут сырое: {line}");
        let old = want.insert((file.to_string(), function.to_string()), (r.parse::<usize>().unwrap(), n));
        assert!(old.is_none(), "{LIST}: строка дважды: {line}");
    }
    let mut got = BTreeMap::new();
    for (rel, text) in sources().into_iter().filter(|(rel, _)| !rel.starts_with("src/venues/")) {
        for (function, n) in found(&text) {
            got.insert((rel.clone(), function), n);
        }
    }
    let extra: Vec<_> = got.iter().filter(|(k, n)| want.get(*k) != Some(*n)).collect();
    let gone: Vec<_> = want.iter().filter(|(k, _)| !got.contains_key(*k)).collect();
    assert!(extra.is_empty(), "деньги без строки или в другом числе ({LIST}): {extra:#?}");
    assert!(gone.is_empty(), "строки без места в коде ({LIST}): {gone:#?}");
}

/// Сумму факта переводит только deal_cash.rs и тот, кому он отдаёт снимок: множитель курсов сделки больше никто не берёт.
#[test]
fn deal_rates_are_applied_in_one_place() {
    let who: Vec<String> = sources()
        .into_iter()
        .filter(|(_, text)| code(text).iter().any(|l| l.text.contains("Rates::of_deal(")))
        .map(|(rel, _)| rel)
        .collect();
    assert_eq!(who, ["src/core/cash_unit.rs", "src/core/deal_cash.rs"]);
}

#[test]
fn guard_sees_a_forgotten_place() {
    check_reading();
    let text = "fn one(d: &mut Deal, r: &R) {\n    d.invested += r.filled_qty * r.avg_price; // .avg_price\n    if d.spent == x && d.proceeds >= y {}\n}\n\
                fn two(d: &mut Deal) {\n    d.proceeds = one;\n    d.spent -= two;\n    d.proceeds_ledger = 1;\n}\n\
                fn three(d: &mut Deal, r: &R) {\n    super::deal_book::spend(d, kind, r.fee_in(quote));\n}\n";
    let got = found(text);
    assert_eq!((got["one"], got["two"], got["three"]), ((1, 1), (0, 2), (1, 1)));
}
