//! Файл: tests/lock_scan/region.rs
//! Что делает: область удержания guard замка (let / match / if let / for / условие / оператор), вызовы по пути в
//! области и импорты модуля — для сторожа tests/core_lock_reentry_guard.rs.
//! Кто вызывает: lock_scan/check.rs.
//! От чего зависит: lock_scan/mod.rs (close, ident).

use super::{close, ident};

/// Что делает: слова текста через один пробел. Ошибок нет.
pub fn words(b: &[u8]) -> String {
    String::from_utf8_lossy(b)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Что делает: где guard замка [at, end) перестаёт держаться: `let g = замок;` — до конца блока или drop(g);
/// `match`/`if let`/`for`/`while let` — до конца их блока; условие `if`/`while` — до `{`; иначе — до конца оператора.
/// Принимает: текст, тело функции, замок. Возвращает: конец области. Ошибок нет.
pub fn held(t: &[u8], body: (usize, usize), (at, end): (usize, usize)) -> usize {
    let (mut s, mut d) = (at, 0i32);
    while s > body.0 {
        match t[s - 1] {
            b')' | b']' | b'}' => d += 1,
            b'(' | b'[' | b'{' if d == 0 => break,
            b'(' | b'[' | b'{' => d -= 1,
            b';' if d == 0 => break,
            _ => {}
        }
        s -= 1;
    }
    let head = words(&t[s..at]);
    // stop_brace: остановиться на `{` своей глубины; иначе — на `;` или закрытии охватывающей скобки.
    let scan = |stop_brace: bool| {
        let mut d = 0i32;
        for (k, &c) in t.iter().enumerate().take(body.1).skip(end) {
            match c {
                b'{' if stop_brace && d == 0 => return k,
                b'(' | b'[' | b'{' => d += 1,
                b')' | b']' | b'}' if d == 0 => return k,
                b')' | b']' | b'}' => d -= 1,
                b';' if d == 0 => return k,
                _ => {}
            }
        }
        body.1
    };
    let next = t[end..body.1].iter().find(|c| !c.is_ascii_whitespace());
    if let Some(name) = head.strip_prefix("let ").and_then(|h| h.strip_suffix(" ="))
        && next == Some(&b';')
    {
        let name = name.trim_start_matches("mut ");
        let mut d = 0i32;
        let mut stop = body.1;
        for (k, &c) in t.iter().enumerate().take(body.1).skip(end) {
            match c {
                b'{' => d += 1,
                b'}' if d == 0 => {
                    stop = k;
                    break;
                }
                b'}' => d -= 1,
                _ => {}
            }
        }
        let pat = format!("drop({name})");
        return t[end..stop]
            .windows(pat.len())
            .position(|w| w == pat.as_bytes())
            .map_or(stop, |p| end + p);
    }
    let scrutinee = head.starts_with("match ")
        || head == "match"
        || head.starts_with("for ")
        || head.contains("if let ")
        || head.starts_with("while let ");
    if scrutinee && !head.starts_with("let ") {
        let b = scan(true);
        return if t.get(b) == Some(&b'{') {
            close(t, b, (b'{', b'}'))
        } else {
            b
        };
    }
    if head.starts_with("if ") || head.starts_with("while ") || head.starts_with("else if ") {
        return scan(true);
    }
    scan(false)
}

/// Что делает: вызовы по пути в [a, z) без аргументов `spawn(…)` (задача не под замком): (позиция, квалификатор, имя).
/// Методы (`x.f(`) не входят. Ошибок нет.
pub fn calls(t: &[u8], (a, z): (usize, usize)) -> Vec<(usize, String, String)> {
    let mut out = vec![];
    let mut skip = 0;
    for k in a..z {
        if k < skip || t[k] != b'(' {
            continue;
        }
        let mut s = k;
        while s > a && (ident(t[s - 1]) || t[s - 1] == b':') {
            s -= 1;
        }
        if s > 0 && t[s - 1] == b'.' {
            continue;
        }
        let path = String::from_utf8_lossy(&t[s..k]).to_string();
        let (q, name) = match path.rsplit_once("::") {
            Some((q, n)) => (
                q.rsplit("::").next().unwrap_or("").to_string(),
                n.to_string(),
            ),
            None => (String::new(), path.clone()),
        };
        if name == "spawn" || name == "spawn_blocking" {
            skip = close(t, k, (b'(', b')'));
            continue;
        }
        if name
            .as_bytes()
            .first()
            .is_some_and(|c| c.is_ascii_lowercase())
        {
            out.push((s, q, name));
        }
    }
    out
}

/// Что делает: модуль, из которого файл импортирует `name` (`use …::m::name;` или `use …::m::{…name…};`).
/// Принимает: текст файла, имя. Возвращает: модуль или None. Ошибок нет.
pub fn imported(t: &[u8], name: &str) -> Vec<String> {
    let txt = String::from_utf8_lossy(t);
    let mut out = vec![];
    for st in txt.split(';') {
        let st = st.trim();
        let Some(u) = st
            .strip_prefix("pub ")
            .unwrap_or(st)
            .trim_start_matches("(super) ")
            .trim_start_matches("(crate) ")
            .strip_prefix("use ")
        else {
            continue;
        };
        let u: String = u.split_whitespace().collect();
        if let Some(p) = u.strip_suffix(&format!("::{name}")) {
            out.push(p.rsplit("::").next().unwrap_or("").to_string());
        } else if let Some((p, list)) = u.split_once("::{")
            && list.trim_end_matches('}').split(',').any(|x| x == name)
        {
            out.push(p.rsplit("::").next().unwrap_or("").to_string());
        }
    }
    out
}
