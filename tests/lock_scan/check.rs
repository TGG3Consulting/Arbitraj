//! Файл: tests/lock_scan/check.rs
//! Что делает: транзитивный разбор «под замком поля Inner — тот же замок ещё раз» (правило — шапка
//! tests/core_lock_reentry_guard.rs): замки функций, вызовы по пути, замыкание по цепочке вызовов, нарушения с цепочкой.
//! Кто вызывает: tests/core_lock_reentry_guard.rs.
//! От чего зависит: lock_scan/mod.rs, lock_scan/region.rs.

use std::collections::{HashMap, HashSet};

use super::region::{calls, held, imported};
use super::{Func, Src, funcs, locks};

/// Итог разбора: нарушения и сколько замков полей Inner найдено.
pub struct Report {
    pub bad: Vec<String>,
    pub locks: usize,
}

/// Что делает: разбор (см. шапку). Принимает: исходники ядра, поля Inner под замком. Возвращает: Report. Ошибок нет.
pub fn check(srcs: &[Src], fields: &HashSet<String>) -> Report {
    let fs = funcs(srcs);
    let mut by: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, f) in fs.iter().enumerate() {
        by.entry((f.module.clone(), f.name.clone()))
            .or_default()
            .push(i);
    }
    let resolve = |f: &Func, q: &str, name: &str| -> Vec<usize> {
        let key = |m: &str| {
            by.get(&(m.to_string(), name.to_string()))
                .cloned()
                .unwrap_or_default()
        };
        if q.is_empty() || ["super", "crate", "self", "Self"].contains(&q) {
            let same: Vec<usize> = key(&f.module)
                .into_iter()
                .filter(|&i| fs[i].file == f.file)
                .collect();
            if !same.is_empty() || q == "Self" {
                return same;
            }
            return imported(&srcs[f.file].text, name)
                .iter()
                .flat_map(|m| key(m))
                .collect();
        }
        let direct = key(q);
        if !direct.is_empty() {
            return direct;
        }
        // Реэкспорт: `pub use super::r::{name}` в файле модуля q.
        fs.iter()
            .filter(|g| g.module == q)
            .map(|g| g.file)
            .collect::<HashSet<_>>()
            .into_iter()
            .flat_map(|file| imported(&srcs[file].text, name))
            .flat_map(|m| key(&m))
            .collect()
    };
    let lk: Vec<Vec<(usize, usize, String)>> = fs
        .iter()
        .map(|f| locks(&srcs[f.file].text, f.body, fields))
        .collect();
    let callees: Vec<Vec<usize>> = fs
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let c = calls(&srcs[f.file].text, f.body);
            c.iter()
                .flat_map(|(_, q, n)| resolve(f, q, n))
                .filter(|&j| j != i)
                .collect()
        })
        .collect();
    // Поле → следующий шаг цепочки (None — функция берёт замок сама).
    let mut trans: Vec<HashMap<String, Option<usize>>> = lk
        .iter()
        .map(|l| l.iter().map(|(_, _, f)| (f.clone(), None)).collect())
        .collect();
    loop {
        let mut changed = false;
        for i in 0..fs.len() {
            for &c in &callees[i] {
                let add: Vec<String> = trans[c]
                    .keys()
                    .filter(|k| !trans[i].contains_key(*k))
                    .cloned()
                    .collect();
                for k in add {
                    trans[i].insert(k, Some(c));
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let name = |i: usize| format!("{} {}::{}", srcs[fs[i].file].path, fs[i].module, fs[i].name);
    let chain = |mut i: usize, field: &str| {
        let mut out = vec![name(i)];
        while let Some(Some(n)) = trans[i].get(field) {
            i = *n;
            out.push(name(i));
            if out.len() > 30 {
                break;
            }
        }
        out.join(" → ")
    };
    let line = |t: &[u8], p: usize| t[..p].iter().filter(|&&c| c == b'\n').count() + 1;
    let mut bad = vec![];
    for (i, f) in fs.iter().enumerate() {
        let t = &srcs[f.file].text;
        for (at, end, field) in &lk[i] {
            let stop = held(t, f.body, (*at, *end));
            let here = format!("{}:{} замок inner.{field}", srcs[f.file].path, line(t, *at));
            for (p, _, f2) in &lk[i] {
                if p > at && *p < stop && f2 == field {
                    bad.push(format!(
                        "{here}: повторно в {}:{}",
                        srcs[f.file].path,
                        line(t, *p)
                    ));
                }
            }
            for (p, q, n) in calls(t, (*end, stop)) {
                for c in resolve(f, &q, &n) {
                    if trans[c].contains_key(field) {
                        bad.push(format!(
                            "{here}: вызов строка {} → {}",
                            line(t, p),
                            chain(c, field)
                        ));
                    }
                }
            }
        }
    }
    Report {
        bad,
        locks: lk.iter().map(Vec::len).sum(),
    }
}
