//! Файл: tests/nocex_579_t7.rs
//! Что делает: решение 579, этап 2, Т7 (проект рев.6, заметки судьи — nocex/design.md §5 И5; таблица Н10, Р3-Н7) —
//! путь DEX ↔ DEX не читает биржевые модули: в коде (комментарии вырезаны) файлов пути — bd/quote/cycle_*.rs,
//! quote/usd_path.rs, quote/bases_liquid.rs, quote/depth_gate.rs, pools/universe_*.rs, place*.rs, core/cycle_*.rs,
//! core/proceeds_*.rs, core/day_*.rs; этапа 2 — cycle_parts.rs, venue_scan.rs, venue_convert.rs, venue_flash.rs,
//! venue_executor.rs, universe_link.rs — нет `core::registry`, `subscribe::` (как имя модуля, не хвост `resubscribe::`),
//! `settlement_market`, `registry_chains`, `.registry.`.
//! Исключения (с причиной): place_pools.rs — Pools П (таблица Н3: reg и holds — реестр адаптера для слушателей кошельков,
//! в П пустой после stop; кругов он не даёт). Засев peer вселенной (parts_universe.rs:131) — вне списка файлов.
//! Кто вызывает: cargo test.
//! От чего зависит: файлы проекта. Моков нет.

/// Путь от корня проекта. Ошибок нет.
fn root(rel: &str) -> String {
    format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"))
}

/// Код без комментариев `//` (вне строковых литералов). Ошибок нет.
fn code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let (mut in_str, mut prev) = (false, ' ');
        let mut cut = line.len();
        for (i, c) in line.char_indices() {
            if c == '"' && prev != '\\' {
                in_str = !in_str;
            }
            if !in_str && c == '/' && prev == '/' {
                cut = i - 1;
                break;
            }
            prev = c;
        }
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    out
}

/// Есть ли шаблон как отдельное слово слева (перед ним не буква, цифра и не `_`). Ошибок нет.
fn has(code: &str, pat: &str) -> bool {
    code.match_indices(pat).any(|(i, _)| {
        let left = code[..i].chars().next_back();
        pat.starts_with('.') || !left.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Файлы каталога `dir` с именем, начинающимся на `prefix` (и `.rs`). Ошибок нет.
fn files(dir: &str, prefix: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root(dir))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(prefix) && n.ends_with(".rs"))
        .map(|n| format!("{dir}/{n}"))
        .collect();
    v.sort();
    v
}

#[test]
fn dexdex_path_reads_no_exchange_modules() {
    let bd = "src/venues/bsc_dex";
    let mut all = Vec::new();
    for (dir, prefix) in [
        (format!("{bd}/quote"), "cycle_"),
        (format!("{bd}/quote"), "usd_path"),
        (format!("{bd}/quote"), "bases_liquid"),
        (format!("{bd}/quote"), "depth_gate"),
        (format!("{bd}/pools"), "universe_"),
        (bd.to_string(), "place"),
        ("src/core".to_string(), "cycle_"),
        ("src/core".to_string(), "proceeds_"),
        ("src/core".to_string(), "day_"),
        // Н5 критики этапа 2: файлы режима П этапа 2.
        (bd.to_string(), "cycle_parts"),
        (bd.to_string(), "venue_scan"),
        (bd.to_string(), "venue_convert"),
        (bd.to_string(), "venue_flash"),
        (bd.to_string(), "venue_executor"),
        (bd.to_string(), "universe_link"),
    ] {
        all.extend(files(&dir, prefix));
    }
    assert!(
        all.len() > 50,
        "список файлов пути DEX ↔ DEX: {}",
        all.len()
    );
    let pats = [
        "core::registry",
        "subscribe::",
        "settlement_market",
        "registry_chains",
        ".registry.",
    ];
    let except = [("src/venues/bsc_dex/place_pools.rs", ".registry.")];
    let mut bad = Vec::new();
    for f in &all {
        let c = code(&std::fs::read_to_string(root(f)).unwrap());
        for p in pats {
            if has(&c, p) && !except.contains(&(f.as_str(), p)) {
                bad.push(format!("{f}: {p}"));
            }
        }
    }
    assert!(bad.is_empty(), "путь DEX ↔ DEX читает биржевое: {bad:#?}");
}
