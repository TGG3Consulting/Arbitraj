//! Файл: tests/core_lock_reentry_guard.rs
//! Что делает: сторож повторного взятия замка ядра по исходникам (живой бот 29.11.2026, сборка 8e2672253, зависание
//! 14:17:26 UTC: DirCtx::build_with держал rd(&core.inner.coins), а usdt_chain::return_net → transfers::network брал
//! чтение той же блокировки ещё раз; std RwLock при ждущем писателе core::rebuild повторное чтение не даёт — все
//! рабочие потоки встали). Правило на весь класс: пока функция ядра держит замок поля Inner (rd/wr/lk(&…inner.<поле>)
//! — guard в `let`, в `match`/`if let`/`for`/`while let` или во временном значении оператора), ни она сама, ни
//! вызываемые ею по пути функции ядра (`m::f(`, `super::m::f(`, `f(` того же модуля или импорта, реэкспорт `pub use`) не
//! берут замок того же поля. Повторное чтение RwLock — взаимная блокировка при ждущем писателе, повторный Mutex —
//! мгновенная. Поля — все `RwLock<…>`/`Mutex<…>` структуры Inner (src/core/inner.rs), списка в тесте нет.
//! Чего сторож не видит: вызовы методов (`x.f(`), замыкания, объявленные до guard, задачи `spawn(…)` (они не под
//! замком — пропускаются намеренно). Полный разбор класса по всему src/ — docs/notes/lock-reentry-audit-2026-11-29.md.
//! Кто вызывает: cargo test.
//! От чего зависит: только исходники src/core (чтение файлов). Моков нет.

mod lock_scan;

use std::collections::HashSet;
use std::path::Path;

use lock_scan::check::check;
use lock_scan::{Src, strip};

/// Что делает: исходники src/core (рекурсивно); `patch` — замена текста одного файла (тест сторожа). Ошибок нет
/// (паника — нет папки).
fn load(patch: Option<(&str, &str, &str)>) -> Vec<Src> {
    fn walk(p: &Path, root: &Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(p)
            .unwrap_or_else(|e| panic!("{p:?}: {e}"))
            .flatten()
        {
            let path = e.path();
            if path.is_dir() {
                walk(&path, root, out);
            } else if path.extension().is_some_and(|x| x == "rs")
                && let Ok(s) = std::fs::read_to_string(&path)
            {
                out.push((
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .to_string(),
                    s,
                ));
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut raw = vec![];
    walk(&root.join("src/core"), root, &mut raw);
    raw.sort();
    raw.into_iter()
        .map(|(path, mut s)| {
            if let Some((file, from, to)) = patch
                && path.ends_with(file)
            {
                assert!(s.contains(from), "{path}: нет «{from}»");
                s = s.replacen(from, to, 1);
            }
            Src {
                text: strip(&s),
                path,
            }
        })
        .collect()
}

/// Что делает: поля структуры Inner под замком (`pub имя: RwLock<…>` / `Mutex<…>`, src/core/inner.rs). Ошибок нет.
fn fields() -> HashSet<String> {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/core/inner.rs"))
        .expect("src/core/inner.rs");
    src.lines()
        .filter_map(|l| {
            let (n, ty) = l.trim().strip_prefix("pub ")?.split_once(':')?;
            let ty = ty.trim().trim_start_matches("std::sync::");
            (ty.starts_with("RwLock<") || ty.starts_with("Mutex<")).then(|| n.trim().to_string())
        })
        .collect()
}

#[test]
fn core_takes_no_inner_lock_twice() {
    let f = fields();
    assert!(
        f.contains("coins") && f.contains("networks") && f.contains("deals"),
        "поля Inner не прочитаны: {f:?}"
    );
    let r = check(&load(None), &f);
    // Сторож не пустой: замков полей Inner в ядре сотни (на 29.11.2026 — больше 400).
    assert!(r.locks > 100, "найдено замков: {} — разбор сломан", r.locks);
    assert!(
        r.bad.is_empty(),
        "зависание 29.11.2026 14:17: под замком поля Inner тот же замок берётся ещё раз (std RwLock при ждущем писателе / \
         Mutex — взаимная блокировка). Сократите область guard (копия и drop до вызова):\n{}",
        r.bad.join("\n")
    );
}

#[test]
fn guard_catches_dirctx_hang_of_2026_11_29() {
    // Тот же исходник ядра без правки e8fe375c5 (drop(coins) в DirCtx::build_with) — сторож обязан увидеть цепочку.
    let src = load(Some(("core/dirctx.rs", "drop(coins);", "")));
    let r = check(&src, &fields());
    assert!(
        r.bad.iter().any(|b| b.contains("core/dirctx.rs")
            && b.contains("inner.coins")
            && b.contains("return_net")
            && b.contains("transfers::network")),
        "сторож не увидел повторное rd(&core.inner.coins) в DirCtx::build_with:\n{}",
        r.bad.join("\n")
    );
}
