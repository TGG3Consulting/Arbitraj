//! Файл: tests/lock_scan/mod.rs
//! Что делает: разбор исходников ядра для сторожа tests/core_lock_reentry_guard.rs — очистка текста от комментариев и
//! строк, функции с телами, замки полей Inner (rd/wr/lk(&…inner.<поле>)).
//! Кто вызывает: tests/core_lock_reentry_guard.rs (через region.rs и check.rs).
//! От чего зависит: только std.

pub mod check;
pub mod region;

use std::collections::HashSet;
use std::path::Path;

/// Функция: модуль (имя файла; у mod.rs — папки), имя, файл, тело [начало, конец) в очищенном тексте файла.
pub struct Func {
    pub module: String,
    pub name: String,
    pub file: usize,
    pub body: (usize, usize),
}

/// Исходник ядра: путь и текст без комментариев и строк (байты; позиции и переводы строк сохранены).
pub struct Src {
    pub path: String,
    pub text: Vec<u8>,
}

/// Что делает: заменяет пробелами комментарии, строки (в т.ч. сырые) и символьные литералы. Принимает: текст.
/// Возвращает: байты той же длины. Ошибок нет.
pub fn strip(src: &str) -> Vec<u8> {
    let b = src.as_bytes();
    let mut o = b.to_vec();
    let (n, mut i) = (b.len(), 0);
    let blank = |o: &mut Vec<u8>, a: usize, z: usize| {
        (a..z.min(n)).for_each(|k| {
            if o[k] != b'\n' {
                o[k] = b' '
            }
        })
    };
    let id = |k: usize| k > 0 && (b[k - 1].is_ascii_alphanumeric() || b[k - 1] == b'_');
    while i < n {
        let end = if b[i..].starts_with(b"//") {
            b[i..].iter().position(|&c| c == b'\n').map_or(n, |p| i + p)
        } else if b[i..].starts_with(b"/*") {
            let (mut d, mut k) = (1, i + 2);
            while k < n && d > 0 {
                if b[k..].starts_with(b"/*") {
                    d += 1;
                    k += 2
                } else if b[k..].starts_with(b"*/") {
                    d -= 1;
                    k += 2
                } else {
                    k += 1
                }
            }
            k
        } else if !id(i) && (b[i] == b'r' || b[i..].starts_with(b"br")) && {
            let s = i + if b[i] == b'b' { 2 } else { 1 };
            let h = b[s..].iter().take_while(|&&c| c == b'#').count();
            b.get(s + h) == Some(&b'"')
        } {
            let s = i + if b[i] == b'b' { 2 } else { 1 };
            let h = b[s..].iter().take_while(|&&c| c == b'#').count();
            let close: Vec<u8> = std::iter::once(b'"')
                .chain(std::iter::repeat_n(b'#', h))
                .collect();
            let from = s + h + 1;
            b[from..]
                .windows(close.len())
                .position(|w| w == close.as_slice())
                .map_or(n, |p| from + p + close.len())
        } else if b[i] == b'"' || (b[i] == b'b' && b.get(i + 1) == Some(&b'"') && !id(i)) {
            let mut k = i + if b[i] == b'b' { 2 } else { 1 };
            while k < n && b[k] != b'"' {
                k += if b[k] == b'\\' { 2 } else { 1 }
            }
            k + 1
        } else if b[i] == b'\'' {
            let len = match b.get(i + 1) {
                Some(b'\\') => 0,
                Some(&c) if c >= 0xF0 => 4,
                Some(&c) if c >= 0xE0 => 3,
                Some(&c) if c >= 0xC0 => 2,
                _ => 1,
            };
            if len == 0 {
                b[i + 2..]
                    .iter()
                    .position(|&c| c == b'\'')
                    .map_or(n, |p| i + 3 + p)
            } else if b.get(i + 1 + len) == Some(&b'\'') {
                i + 2 + len
            } else {
                i + 1
            }
        } else {
            i + 1
        };
        if end > i + 1 || b[i] == b'"' {
            blank(&mut o, i, end)
        }
        i = end.max(i + 1);
    }
    o
}

/// Что делает: индекс закрывающей скобки для открывающей в `at`. Ошибок нет (нет пары — конец текста).
pub fn close(t: &[u8], at: usize, (op, cl): (u8, u8)) -> usize {
    let mut d = 0;
    for (k, &c) in t.iter().enumerate().skip(at) {
        if c == op {
            d += 1
        } else if c == cl {
            d -= 1;
            if d == 0 {
                return k;
            }
        }
    }
    t.len()
}

pub fn ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Что делает: все функции с телом. Принимает: исходники. Возвращает: функции. Ошибок нет.
pub fn funcs(srcs: &[Src]) -> Vec<Func> {
    let mut out = vec![];
    for (fi, s) in srcs.iter().enumerate() {
        let t = &s.text;
        let p = Path::new(&s.path);
        let stem = p.file_stem().unwrap().to_string_lossy().to_string();
        let module = if stem == "mod" {
            p.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string()
        } else {
            stem
        };
        let mut i = 0;
        while let Some(k) = t[i..].windows(3).position(|w| w == b"fn ").map(|k| i + k) {
            i = k + 3;
            if k > 0 && ident(t[k - 1]) {
                continue;
            }
            let name: String = t[i..]
                .iter()
                .take_while(|&&c| ident(c))
                .map(|&c| c as char)
                .collect();
            let (mut j, mut d) = (i, 0i32);
            while j < t.len() && !(d == 0 && (t[j] == b'{' || t[j] == b';')) {
                d += match t[j] {
                    b'(' | b'[' => 1,
                    b')' | b']' => -1,
                    _ => 0,
                };
                j += 1;
            }
            if j < t.len() && t[j] == b'{' && !name.is_empty() {
                out.push(Func {
                    module: module.clone(),
                    name,
                    file: fi,
                    body: (j, close(t, j, (b'{', b'}'))),
                });
            }
        }
    }
    out
}

/// Что делает: замки полей Inner в [a, z): (позиция, конец выражения, поле). Ошибок нет.
pub fn locks(
    t: &[u8],
    (a, z): (usize, usize),
    fields: &HashSet<String>,
) -> Vec<(usize, usize, String)> {
    let mut out = vec![];
    for k in a..z.saturating_sub(4) {
        let w = &t[k..k + 4];
        if !(w == b"rd(&" || w == b"wr(&" || w == b"lk(&")
            || (k > 0 && (ident(t[k - 1]) || t[k - 1] == b'.'))
        {
            continue;
        }
        let arg: String = t[k + 4..]
            .iter()
            .take_while(|&&c| ident(c) || c == b'.')
            .map(|&c| c as char)
            .collect();
        let end = k + 4 + arg.len();
        if t.get(end) != Some(&b')') {
            continue;
        }
        if let Some((pre, f)) = arg.rsplit_once('.')
            && pre.ends_with("inner")
            && fields.contains(f)
        {
            out.push((k, end + 1, f.to_string()));
        }
    }
    out
}
