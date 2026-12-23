//! Файл: tests/step_gas_guard.rs
//! Что делает: решение 585 ч. 4 (проект Р3, суд) — сторож единого газа шага: газ шага пути читается только через
//! quote/step_gas.rs units (котировка, выбор маршрута графа, газ круга, цена круга, оценка круга, газ пути). Прямое
//! чтение `usable.gas` в коде котировки и исполнения — ошибка с именем файла (присваивания замера — разрешены: они
//! задают сам замер, а не читают его). Поведение прочих видов прежнее: units = Usable.gas без книги (unit-тест в
//! step_gas.rs держит это правилом кода).
//! Кто вызывает: cargo test. От чего зависит: исходники src/venues/bsc_dex. Моков нет.
use std::path::{Path, PathBuf};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).expect("папка").flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn step_gas_is_read_only_through_units() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/venues/bsc_dex");
    let mut files = Vec::new();
    walk(&root, &mut files);
    let mut bad = Vec::new();
    for f in files {
        if f.ends_with("quote/step_gas.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&f).expect("файл");
        for (n, line) in text.lines().enumerate() {
            let Some(at) = line.find("usable.gas") else { continue };
            let rest = line[at + "usable.gas".len()..].trim_start();
            // Присваивание замера (`usable.gas = …`) — не чтение.
            if rest.starts_with('=') && !rest.starts_with("==") {
                continue;
            }
            bad.push(format!("{}:{}", f.strip_prefix(&root).unwrap_or(&f).display(), n + 1));
        }
    }
    assert!(bad.is_empty(), "газ шага читается мимо quote/step_gas.rs units: {bad:?}");
}
