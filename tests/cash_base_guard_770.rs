//! Файл: tests/cash_base_guard_770.rs
//! Что делает: сторож решения 770 — забытая валюта. Основная валюта (Cash::Base) соберётся где угодно и молча возьмёт
//! основную пару, поэтому каждое такое место рабочего кода src — строка tests/data/multicur_770/cash_base.txt с причиной:
//! «постоянно: …» или «заменит П…». Ищутся и Cash::default, и `cash: Default::default()`. Новое место без строки, лишняя строка или другое число — красный.
//! Тестовый код (*_tests.rs, папки тестов, #[cfg(test)]) не проверяется: торгует не он.
//! Кто вызывает: cargo test.
//! От чего зависит: исходники src, список. Моков нет.
//! Настройки: нет.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const LIST: &str = "tests/data/multicur_770/cash_base.txt";

/// Виды записи основной валюты: `Cash::default` — и вызовом, и ссылкой на функцию; `Default::default()` — у поля cash.
const FORMS: [&str; 3] = ["Cash::Base", "Cash::default", "cash: Default::default()"];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Тестовый ли файл — по имени и папке.
fn test_file(rel: &str) -> bool {
    let mut parts: Vec<&str> = rel.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    name == "tests.rs"
        || ["_tests.rs", "_test.rs", "_test_venue.rs"].iter().any(|x| name.ends_with(x))
        || parts.iter().any(|d| *d == "tests" || d.ends_with("_tests"))
}

/// Имя функции, если строка её объявляет.
fn fn_name(line: &str) -> Option<String> {
    line.match_indices("fn ").find_map(|(i, _)| {
        let glued = line[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_');
        let name: String =
            line[i + 3..].trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        (!glued && !name.is_empty()).then_some(name)
    })
}

/// Места основной валюты в тексте файла: функция → сколько. Комментарии и код под #[cfg(test)] не считаются.
fn found(text: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    let (mut function, mut test, mut end) = ("-".to_string(), false, None::<String>);
    for raw in text.split('\n') {
        if let Some(last) = &end {
            if raw == last {
                end = None;
            }
            continue;
        }
        let line = raw.split("//").next().unwrap_or_default();
        let t = line.trim();
        if t == "#[cfg(test)]" {
            test = true;
            continue;
        }
        if test {
            if t.is_empty() || t.starts_with("#[") {
                continue;
            }
            test = false;
            if !t.ends_with(';') && !t.ends_with('}') {
                end = Some(format!("{}}}", &raw[..raw.len() - raw.trim_start().len()]));
            }
            continue;
        }
        if let Some(n) = fn_name(line) {
            function = n;
        }
        let n: usize = FORMS.iter().map(|x| line.matches(x).count()).sum();
        if n > 0 {
            *out.entry(function.clone()).or_default() += n;
        }
    }
    out
}

/// Все файлы .rs папки.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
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
    let mut files = vec![];
    sources(&root().join("src"), &mut files);
    let mut got = BTreeMap::new();
    for p in files {
        let rel = p.strip_prefix(root()).unwrap().to_string_lossy().replace('\\', "/");
        if test_file(&rel) {
            continue;
        }
        for (function, n) in found(&std::fs::read_to_string(&p).unwrap()) {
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
    let code = "use x::Cash;\nfn one() {\n    let a = Cash::Base; // Cash::Base\n    let b = (Cash::default(), Cash::Base);\n}\n\
                fn four() {\n    X { cash: Default::default(), buy_cash: Default::default() };\n    c.unwrap_or_else(Cash::default);\n}\n\
                #[cfg(test)]\nmod tests {\n    fn two() {\n        Cash::Base;\n    }\n}\n\
                #[cfg(test)]\nmod more;\npub(crate) async fn three<T>(c: T) -> Cash { Cash::Base }\n";
    let got = found(code);
    assert_eq!(got, BTreeMap::from([("one".to_string(), 3), ("four".to_string(), 3), ("three".to_string(), 1)]));
    assert!(test_file("src/core/cash_tests.rs") && test_file("src/venues/x/tests/a.rs") && !test_file("src/core/ask.rs"));
}
