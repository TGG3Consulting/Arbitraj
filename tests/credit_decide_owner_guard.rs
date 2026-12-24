//! Файл: tests/credit_decide_owner_guard.rs
//! Что делает: сторож решения 660 по исходникам src — у решения «доля ждущей сделки» один владелец. Доля писалась после
//! снятия замка счёта: две сделки могли решить по одному снимку и продать одни монеты дважды. Теперь:
//! - `credit_apply::decide` зовёт только core/credit_decide.rs (под замком счёта);
//! - `confirm` записи зачисления (credit_fact.rs) зовут только core/credit_apply.rs (доля) и core/credit_rest.rs
//!   (остаток, тоже под замком); импорт по имени (`use …::credit_fact::{…confirm…}`) и импорт под другим именем в
//!   остальных файлах запрещён — иначе короткий вызов сторож не увидел бы;
//! - прежнего `own` в core/credit_apply.rs нет.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: исходники src (читает как текст). Моков нет.

use std::path::Path;

/// Исходники src: (путь от src, текст без комментариев и пробелов).
fn sources(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, root, out);
            continue;
        }
        let name = p.strip_prefix(root).unwrap().to_string_lossy();
        let name = name.replace('\\', "/");
        if name.ends_with(".rs") {
            let raw = std::fs::read_to_string(&p).unwrap();
            let code = raw.lines().map(|l| l.split("//").next().unwrap_or(""));
            out.push((name, code.flat_map(str::split_whitespace).collect()));
        }
    }
}

fn all() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = vec![];
    sources(&root, &root, &mut out);
    assert!(out.len() > 100, "исходники найдены");
    out.sort();
    out
}

/// Файлы, где встречается хоть одна из строк.
fn with(files: &[(String, String)], what: &[&str]) -> Vec<String> {
    let hit = |t: &String| what.iter().any(|w| t.contains(w));
    let found = files.iter().filter(|(_, t)| hit(t));
    found.map(|(f, _)| f.clone()).collect()
}

/// Импорт имени `item` из модуля `module` (`module::item;`, `module::{…item…}`, `… as …`). Ошибок нет.
fn imports(text: &str, module: &str, item: &str) -> bool {
    let marker = format!("{module}::");
    text.split(marker.as_str()).skip(1).any(|t| {
        if let Some(list) = t.strip_prefix('{') {
            let list = list.split('}').next().unwrap_or("");
            return list
                .split(',')
                .any(|x| x == item || x.starts_with(&format!("{item}as")));
        }
        t.starts_with(&format!("{item};")) || t.starts_with(&format!("{item}as"))
    })
}

/// Псевдонимы модуля credit_fact в файле (`credit_fact as cf` → «cf»; без пробелов — «credit_fact» + «ascf;»).
fn aliases(text: &str) -> Vec<String> {
    text.split("credit_factas")
        .skip(1)
        .filter_map(|t| t.split([';', ',', '}']).next().map(str::to_string))
        .collect()
}

#[test]
fn share_of_waiting_deal_has_one_owner() {
    let files = all();
    let decide = with(&files, &["credit_apply::decide("]);
    assert_eq!(
        decide,
        ["core/credit_decide.rs"],
        "долю решает только владелец"
    );
    for (f, t) in &files {
        assert!(
            !imports(t, "credit_apply", "decide"),
            "{f}: decide по имени"
        );
    }
    let apply = &files
        .iter()
        .find(|x| x.0 == "core/credit_apply.rs")
        .unwrap()
        .1;
    assert!(!apply.contains("fnown("), "прежнего own нет");
}

#[test]
fn credit_is_confirmed_only_under_account_lock() {
    let files = all();
    let mut found = with(&files, &["credit_fact::confirm("]);
    for (f, t) in files.iter().filter(|(f, _)| f != "core/credit_fact.rs") {
        let short = aliases(t)
            .iter()
            .any(|a| t.contains(&format!("{a}::confirm(")));
        if short || imports(t, "credit_fact", "confirm") {
            found.push(f.clone());
        }
    }
    found.sort();
    found.dedup();
    assert_eq!(found, ["core/credit_apply.rs", "core/credit_rest.rs"]);
}

#[test]
fn guard_sees_hidden_imports() {
    assert!(imports(
        "usesuper::credit_fact::{Basis,confirm};",
        "credit_fact",
        "confirm"
    ));
    assert!(imports(
        "usesuper::credit_fact::confirmasc;",
        "credit_fact",
        "confirm"
    ));
    assert!(!imports(
        "super::credit_fact::confirm(deal,q);",
        "credit_fact",
        "confirm"
    ));
    assert_eq!(aliases("usesuper::credit_factascf;"), ["cf"]);
}
