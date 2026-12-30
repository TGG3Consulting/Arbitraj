//! Файл: tests/guard_770_common/mod.rs
//! Что делает: общее чтение исходников для сторожей решения 770: рабочий код src без строк, комментариев и кода под
//! #[cfg(test)] — построчно, с именем функции. Под #[cfg(test)] пропускается ровно одно: поле или значение (до запятой),
//! оператор (до точки с запятой) или блок (по парным скобкам); рабочий код после него виден.
//! Кто вызывает: cash_base_guard_770.rs, ask_door_guard_770.rs, own_px_guard_770.rs.
//! От чего зависит: исходники src. Моков нет.
//! Настройки: нет.
#![allow(dead_code)] // у каждого сторожа свои части

use std::path::{Path, PathBuf};

pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Строка рабочего кода: номер (с 1), функция («-» — вне функций), текст без строк и комментариев.
pub struct Line {
    pub no: usize,
    pub function: String,
    pub text: String,
}

/// Тестовый ли файл — по имени и папке.
pub fn test_file(rel: &str) -> bool {
    let mut parts: Vec<&str> = rel.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    name == "tests.rs"
        || ["_tests.rs", "_test.rs", "_test_venue.rs"].iter().any(|x| name.ends_with(x))
        || parts.iter().any(|d| *d == "tests" || d.ends_with("_tests"))
}

/// Рабочие файлы src: (путь от корня, текст).
pub fn sources() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    walk(&root().join("src"), &mut files);
    files.sort();
    files
        .into_iter()
        .map(|p| (p.strip_prefix(root()).unwrap().to_string_lossy().replace('\\', "/"), p))
        .filter(|(rel, _)| !test_file(rel))
        .map(|(rel, p)| (rel, std::fs::read_to_string(p).unwrap()))
        .collect()
}

/// Конец строкового литерала, начатого в `i` (кавычка, r"…", r#"…"#, b"…"); None — здесь литерала нет.
fn string_end(s: &[char], i: usize) -> Option<usize> {
    if i > 0 && s[i] != '"' && (s[i - 1].is_alphanumeric() || s[i - 1] == '_') {
        return None;
    }
    let mut j = i;
    if s.get(j) == Some(&'b') {
        j += 1;
    }
    let raw = s.get(j) == Some(&'r');
    if raw {
        j += 1;
    }
    let hashes = s[j.min(s.len())..].iter().take_while(|c| **c == '#').count();
    if hashes > 0 && !raw {
        return None;
    }
    j += hashes;
    if s.get(j) != Some(&'"') {
        return None;
    }
    j += 1;
    while j < s.len() {
        if !raw && s[j] == '\\' {
            j += 2;
            continue;
        }
        if s[j] == '"' && s[j + 1..].iter().take(hashes).filter(|c| **c == '#').count() == hashes {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(s.len())
}

/// Конец символьного литерала ('x', '\n', '\u{..}'); None — это время жизни.
fn char_end(s: &[char], i: usize) -> Option<usize> {
    if s.get(i + 1) == Some(&'\\') {
        let from = i + 3;
        return s.get(from..)?.iter().position(|c| *c == '\'').map(|n| from + n + 1);
    }
    (s.get(i + 2) == Some(&'\'')).then_some(i + 3)
}

/// Текст той же длины, где строки, символы и комментарии — пробелы.
fn masked(text: &str) -> Vec<char> {
    let s: Vec<char> = text.chars().collect();
    let mut out = s.clone();
    let mut i = 0;
    while i < s.len() {
        let end = match s[i] {
            '/' if s.get(i + 1) == Some(&'/') => s[i..].iter().position(|c| *c == '\n').map_or(s.len(), |n| i + n),
            '/' if s.get(i + 1) == Some(&'*') => {
                let (mut j, mut depth) = (i + 2, 1);
                while j < s.len() && depth > 0 {
                    match (s[j], s.get(j + 1)) {
                        ('/', Some('*')) => (j, depth) = (j + 2, depth + 1),
                        ('*', Some('/')) => (j, depth) = (j + 2, depth - 1),
                        _ => j += 1,
                    }
                }
                j
            }
            '"' | 'r' | 'b' => string_end(&s, i).unwrap_or(i),
            '\'' => char_end(&s, i).unwrap_or(i),
            _ => i,
        };
        for c in &mut out[i..end.min(s.len())] {
            if *c != '\n' {
                *c = ' ';
            }
        }
        i = end.max(i + 1);
    }
    out
}

/// Конец того, к чему относится #[cfg(test)], начиная с `i` (после атрибута).
fn item_end(s: &[char], mut i: usize) -> usize {
    // Следующие атрибуты и пробелы.
    loop {
        while i < s.len() && s[i].is_whitespace() {
            i += 1;
        }
        if s.get(i) != Some(&'#') {
            break;
        }
        while i < s.len() && s[i] != ']' {
            i += 1;
        }
        i += 1;
    }
    let head: String = s[i..].iter().take(120).collect();
    let words = head.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty());
    const ITEMS: [&str; 14] =
        ["fn", "mod", "impl", "struct", "enum", "trait", "use", "static", "const", "type", "let", "extern", "union", "macro_rules"];
    const BEFORE: [&str; 7] = ["pub", "crate", "super", "in", "self", "async", "unsafe"];
    let item = words.into_iter().find(|w| !BEFORE.contains(w)).is_some_and(|w| ITEMS.contains(&w));
    let mut depth = 0i32;
    while i < s.len() {
        match s[i] {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth < 0 {
                    return i;
                }
                if depth == 0 && s[i] == '}' {
                    return i + 1;
                }
            }
            ';' if depth == 0 => return i + 1,
            ',' if depth == 0 && !item => return i + 1,
            _ => {}
        }
        i += 1;
    }
    i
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

/// Рабочий код файла построчно (шапка).
pub fn code(text: &str) -> Vec<Line> {
    let mut s = masked(text);
    let mark: Vec<char> = "#[cfg(test)]".chars().collect();
    let mut i = 0;
    while i + mark.len() <= s.len() {
        if s[i..i + mark.len()] == mark[..] {
            let end = item_end(&s, i + mark.len()).min(s.len());
            for c in &mut s[i..end] {
                if *c != '\n' {
                    *c = ' ';
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    let clean: String = s.into_iter().collect();
    let mut function = "-".to_string();
    clean
        .split('\n')
        .enumerate()
        .map(|(n, line)| {
            if let Some(name) = fn_name(line) {
                function = name;
            }
            Line { no: n + 1, function: function.clone(), text: line.to_string() }
        })
        .collect()
}

/// Самопроверка чтения: что пропускается под #[cfg(test)], а что после него видно. Зовёт каждый сторож.
pub fn check_reading() {
    let text = r##"struct S {
    #[cfg(test)]
    seen: Vec<(u8, u8)>,
    kept: HIT,
}
fn work() {
    #[cfg(test)]
    COUNT.with(|c| {
        c.set(MISS);
    });
    HIT; // MISS
    let t = "MISS";
    let u = r#"MISS " MISS"#;
    let c = ('"', HIT, '\'', HIT);
    #[cfg(test)]
    #[allow(unused)]
    fn inner<A, B>(a: A, b: B) {
        MISS
    }
    S { #[cfg(test)] seen: MISS, kept: HIT };
}
#[cfg(test)]
mod tests {
    fn two() {
        MISS
    }
}
#[cfg(test)]
#[path = "x_tests.rs"]
mod more;
pub(crate) async fn after<'a>(c: &'a str) -> &'a str { HIT /* MISS */ }
"##;
    let lines = code(text);
    assert!(lines.iter().all(|l| !l.text.contains("MISS")), "{:?}", lines.iter().map(|l| &l.text).collect::<Vec<_>>());
    let hits: Vec<(String, usize)> = lines
        .iter()
        .filter(|l| l.text.contains("HIT"))
        .map(|l| (l.function.clone(), l.text.matches("HIT").count()))
        .collect();
    let want = [("-", 1), ("work", 1), ("work", 2), ("work", 1), ("after", 1)];
    assert_eq!(hits, want.map(|(f, n)| (f.to_string(), n)));
    assert!(test_file("src/core/cash_tests.rs") && test_file("src/venues/x/tests/a.rs") && !test_file("src/core/ask.rs"));
}
