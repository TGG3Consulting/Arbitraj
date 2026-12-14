//! Файл: replay/assemble.rs
//! Что делает: итоговый файл прогона cycle_replay из контрольных точек (ckpt.rs) — байт в байт тот же, что row::text
//! по всем строкам (устойчивая сортировка по id). Потоково: каждая часть отсортирована по id; если части и
//! источники, упорядоченные по первому id, идут строго по возрастанию (последний id предыдущей < первого следующей) —
//! их конкатенация и есть сортировка по id, файл пишется частями без загрузки всех строк в память. Иначе (пересечение
//! диапазонов id — например id окна с «:» или номер строки длиннее 8 цифр) — старый путь: все строки в памяти,
//! в порядке «источник по номеру → часть», та же устойчивая сортировка по id.
//! Запись — во временный файл и rename. Счёт категорий (точно / приблизительно / нет входа) — для строки итога.
//! Кто вызывает: replay/run.rs.
//! От чего зависит: replay/{ckpt,sched,row}.rs.
//! Настройки: нет.

use std::io::Write;
use std::path::Path;

use serde::Deserialize;

use super::ckpt::{self, Info};
use super::sched::Src;

/// Счёт строк по категориям.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Counts {
    pub exact: u64,
    pub approx: u64,
    pub no_input: u64,
}

/// Поля строки для сортировки и счёта.
#[derive(Deserialize)]
struct Key {
    id: String,
    category: String,
}

/// Что делает: собрать файл (см. шапку). Принимает: папку контрольных точек, источники, путь результата.
/// Возвращает: счёт категорий. Ошибки: текст — источник не готов, часть битая, ввод-вывод.
pub fn assemble(ck: &Path, srcs: &[Src], out: &Path) -> Result<Counts, String> {
    // Части каждого источника по номеру, со сводками.
    let mut all: Vec<Vec<(std::path::PathBuf, Info)>> = vec![];
    for s in srcs {
        let d = ckpt::read_done(&ckpt::done_path(ck, &s.name))
            .filter(|d| d.id == s.id)
            .ok_or_else(|| format!("источник {} не досчитан (нет отметки готовности)", s.id))?;
        let mut parts = vec![];
        for p in 0..d.parts {
            let path = ckpt::part_path(ck, &s.name, p);
            let info =
                ckpt::check_part(&path).ok_or_else(|| format!("часть {} битая", path.display()))?;
            parts.push((path, info));
        }
        all.push(parts);
    }
    let mut seq: Vec<&(std::path::PathBuf, Info)> =
        all.iter().flatten().filter(|(_, i)| i.rows > 0).collect();
    seq.sort_by(|a, b| a.1.first.cmp(&b.1.first));
    let ordered = seq.windows(2).all(|w| w[0].1.last < w[1].1.first);
    let tmp = out.with_extension("assemble.tmp");
    let f = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut w = std::io::BufWriter::new(f);
    let mut c = Counts::default();
    let mut put = |line: &str, c: &mut Counts| -> Result<(), String> {
        let k: Key = serde_json::from_str(line).map_err(|e| format!("строка части: {e}"))?;
        match k.category.as_str() {
            super::row::EXACT => c.exact += 1,
            super::row::APPROX => c.approx += 1,
            _ => c.no_input += 1,
        }
        writeln!(w, "{line}").map_err(|e| format!("{}: {e}", tmp.display()))
    };
    if ordered {
        for (path, _) in seq {
            for l in ckpt::part_lines(path)? {
                put(&l, &mut c)?;
            }
        }
    } else {
        let mut lines: Vec<(String, String)> = vec![];
        for (path, _) in all.iter().flatten() {
            for l in ckpt::part_lines(path)? {
                let k: Key = serde_json::from_str(&l).map_err(|e| format!("строка части: {e}"))?;
                lines.push((k.id, l));
            }
        }
        lines.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, l) in &lines {
            put(l, &mut c)?;
        }
    }
    drop(put);
    let f = w
        .into_inner()
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.sync_all()
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, out).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(c)
}
