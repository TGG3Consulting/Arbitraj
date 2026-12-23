//! Файл: tests/record_ignore_guard.rs
//! Что делает: сторож `#[ignore]` (решение 585 ч. 4, критика проекта К8, реализации п. 4 и В1): у КАЖДОГО `#[ignore]` в
//! tests и src (рекурсивно) есть строка таблицы tests/data/record_ignore_table.tsv (формат — в её шапке) — «ждёт записи»
//! с условием (есть / поле / новее) или «вручную» с причиной. Ошибки сторожа:
//! 1. `#[ignore]` без текста причины;
//! 2. `#[ignore]` без строки таблицы;
//! 3. условие записи выполнено, а метка осталась — «запись пришла, сними метку (или обнови условие)»;
//! 4. строка таблицы не по формату, повторяется или указывает на функцию, которой нет.
//!
//! Строка без метки (метку сняли) — не ошибка: сторожит от возврата метки при готовой записи.
//! Кто вызывает: cargo test.
//! От чего зависит: таблица, файлы tests/**/*.rs и src/**/*.rs, папки tests/data. Моков нет.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const TABLE: &str = "tests/data/record_ignore_table.tsv";

/// Что делает: пути записи по шаблону («папка_*/файл» или точный путь) с именем папки набора. Паника — нет tests/data.
fn resolve(root: &Path, pattern: &str) -> Vec<(String, PathBuf)> {
    let data = root.join("tests/data");
    let Some((prefix, rest)) = pattern.split_once('*') else {
        let p = data.join(pattern);
        return if p.exists() { vec![(pattern.to_string(), p)] } else { Vec::new() };
    };
    let file = rest.trim_start_matches('/');
    std::fs::read_dir(&data)
        .expect("tests/data")
        .filter_map(|d| d.ok())
        .filter_map(|d| d.file_name().to_str().map(|n| (n.to_string(), d.path())))
        .filter(|(n, p)| n.starts_with(prefix) && p.is_dir())
        .map(|(n, p)| (n, if file.is_empty() { p } else { p.join(file) }))
        .filter(|(_, p)| p.exists())
        .collect()
}

/// Что делает: пришла ли запись строки таблицы (поля — после имени теста). Возвращает: да/нет («вручную» — всегда нет).
/// Ошибки: строка не по формату.
fn arrived(root: &Path, fields: &[&str]) -> Result<bool, String> {
    if fields.iter().any(|f| f.trim().is_empty()) {
        return Err("пустое поле".into());
    }
    match fields {
        ["вручную", _] => Ok(false),
        ["есть", paths] => Ok(paths.split(' ').all(|p| !resolve(root, p).is_empty())),
        ["поле", path, text] => Ok(resolve(root, path)
            .iter()
            .any(|(_, p)| std::fs::read_to_string(p).is_ok_and(|t| t.contains(text)))),
        ["новее", path, date] => {
            let prefix = path.split_once('*').map(|(p, _)| p).ok_or("«новее» — только для папка_*")?;
            Ok(resolve(root, path).iter().any(|(n, _)| n.strip_prefix(prefix).is_some_and(|d| d > *date)))
        }
        _ => Err("вид — есть, поле, новее или вручную, число полей — как в шапке таблицы".into()),
    }
}

/// Что делает: все *.rs папки рекурсивно. Паника — папка не читается.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for p in std::fs::read_dir(dir).expect("папка").filter_map(|d| d.ok().map(|d| d.path())) {
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// Что делает: метки #[ignore] файла (и внутри cfg_attr) — (функция под меткой, есть ли текст причины). Ошибок нет.
fn marks(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let attr = line.trim_start();
        let pos = if attr.starts_with("#[ignore") { line.find("ignore") } else { line.find(", ignore").map(|i| i + 2) };
        let Some(i) = pos.filter(|_| attr.starts_with("#[ignore") || attr.starts_with("#[cfg_attr")) else { continue };
        let tail = &text[start + i + "ignore".len()..];
        let reason = tail.trim_start().strip_prefix('=').map(str::trim_start).is_some_and(|r| r.starts_with('"') && !r.starts_with("\"\""));
        let name = tail.split_once("fn ").map(|(_, t)| t.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect());
        out.push((name.unwrap_or_default(), reason));
    }
    out
}

#[test]
fn every_ignore_has_a_row_and_its_record_is_awaited() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let table = std::fs::read_to_string(root.join(TABLE)).expect(TABLE);
    let mut errors = Vec::new();
    let mut rows: HashMap<&str, bool> = HashMap::new();
    for line in table.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        match arrived(root, &fields[1..]) {
            Ok(done) if rows.insert(fields[0], done).is_none() => {}
            Ok(_) => errors.push(format!("{}: строка повторяется", fields[0])),
            Err(why) => errors.push(format!("{}: {why}", fields[0])),
        }
        let (file, name) = fields[0].split_once("::").unwrap_or((fields[0], ""));
        let text = std::fs::read_to_string(root.join(file)).unwrap_or_default();
        if name.is_empty() || !text.contains(&format!("fn {name}(")) {
            errors.push(format!("{}: функции нет — поправь строку", fields[0]));
        }
    }
    let mut files = Vec::new();
    sources(&root.join("tests"), &mut files);
    sources(&root.join("src"), &mut files);
    let mut seen = HashSet::new();
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        for (name, reason) in marks(&text) {
            let key = format!("{rel}::{name}");
            if !reason {
                errors.push(format!("{key}: #[ignore] без текста причины"));
            }
            match rows.get(key.as_str()) {
                None => errors.push(format!("{key}: #[ignore] без строки в {TABLE}")),
                Some(true) => errors.push(format!("{key}: запись есть — сними #[ignore] (или обнови условие в {TABLE})")),
                Some(false) => {}
            }
            seen.insert(key);
        }
    }
    println!("меток #[ignore]: {}, строк таблицы: {}", seen.len(), rows.len());
    assert!(!seen.is_empty(), "меток не найдено — разбор сломан");
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
