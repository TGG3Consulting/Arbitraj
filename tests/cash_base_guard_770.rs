//! Файл: tests/cash_base_guard_770.rs
//! Что делает: сторож решения 770 — забытая валюта. Основная валюта (Cash::Base) соберётся где угодно и молча возьмёт
//! основную пару, поэтому каждое такое место рабочего кода src — строка tests/data/multicur_770/cash_base.txt с причиной:
//! «постоянно: …» или «заменит П…». Ищутся и Cash::default, и `cash: Default::default()`. Новое место без строки, лишняя
//! строка или другое число — красный. Тестовый код (*_tests.rs, папки тестов, #[cfg(test)]) не проверяется: торгует не он.
//! Кто вызывает: cargo test.
//! От чего зависит: guard_770_common (чтение исходников), список. Моков нет.
//! Настройки: нет.

mod guard_770_common;

use std::collections::BTreeMap;

use guard_770_common::{check_reading, code, root, sources};

const LIST: &str = "tests/data/multicur_770/cash_base.txt";

/// Виды записи основной валюты: `Cash::default` — и вызовом, и ссылкой на функцию; `Default::default()` — у поля cash.
const FORMS: [&str; 3] = ["Cash::Base", "Cash::default", "cash: Default::default()"];

/// Места основной валюты в тексте файла: функция → сколько.
fn found(text: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for line in code(text) {
        let n: usize = FORMS.iter().map(|x| line.text.matches(x).count()).sum();
        if n > 0 {
            *out.entry(line.function).or_default() += n;
        }
    }
    out
}

#[test]
fn every_base_currency_has_a_reason() {
    let mut want = BTreeMap::new();
    for line in std::fs::read_to_string(root().join(LIST)).unwrap().lines().filter(|l| !l.trim().is_empty()) {
        let x: Vec<&str> = line.split(" | ").collect();
        let [file, function, n, why] = x[..] else {
            panic!("{LIST}: строка не из четырёх частей: {line}");
        };
        assert!(why.starts_with("постоянно: ") || why.starts_with("заменит П"), "{LIST}: нет причины: {line}");
        let old = want.insert((file.to_string(), function.to_string()), n.parse::<usize>().unwrap());
        assert!(old.is_none(), "{LIST}: строка дважды: {line}");
    }
    let mut got = BTreeMap::new();
    for (rel, text) in sources() {
        for (function, n) in found(&text) {
            got.insert((rel.clone(), function), n);
        }
    }
    let extra: Vec<_> = got.iter().filter(|(k, n)| want.get(*k) != Some(*n)).collect();
    let gone: Vec<_> = want.iter().filter(|(k, _)| !got.contains_key(*k)).collect();
    assert!(extra.is_empty(), "основная валюта без строки или в другом числе ({LIST}): {extra:#?}");
    assert!(gone.is_empty(), "строки без места в коде ({LIST}): {gone:#?}");
}

#[test]
fn guard_sees_a_forgotten_place() {
    check_reading();
    let text = "use x::Cash;\nfn one() {\n    let a = Cash::Base; // Cash::Base\n    let b = (Cash::default(), Cash::Base);\n}\n\
                fn four() {\n    X { cash: Default::default(), buy_cash: Default::default() };\n    c.unwrap_or_else(Cash::default);\n}\n\
                struct S {\n    #[cfg(test)]\n    seen: u8,\n    cash: u8,\n}\nfn after_field() -> Cash { Cash::Base }\n\
                fn after_block() {\n    #[cfg(test)]\n    COUNT.with(|c| {\n        Cash::Base;\n    });\n    Cash::Base\n}\n\
                #[cfg(test)]\nmod tests {\n    fn two() {\n        Cash::Base;\n    }\n}\n\
                #[cfg(test)]\nmod more;\npub(crate) async fn three<T>(c: T) -> Cash { Cash::Base }\n";
    let want = [("one", 3), ("four", 3), ("after_field", 1), ("after_block", 1), ("three", 1)];
    assert_eq!(found(text), BTreeMap::from(want.map(|(f, n)| (f.to_string(), n))));
}
