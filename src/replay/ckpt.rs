//! Файл: replay/ckpt.rs
//! Что делает: контрольные точки прогона cycle_replay в папке --checkpoint-dir. Формат:
//!   manifest.json            — {"v":1,"net":…,"dir":…,"part_points":K}: при --resume должен совпасть (иначе отказ);
//!   <s>.p<NNNNNN>.jsonl      — часть источника (эпизод или окно; <s> = «s» + FNV-1a 64 id источника в hex):
//!                              строки результата (ровно те байты, что в итоговом файле), по id; последняя строка —
//!                              «#end {"rows":N,"fnv":"<FNV-1a 64 строк>","first":id|null,"last":id|null}»;
//!   <s>.done                 — {"id":…,"parts":P,"rows":N}: все P частей источника записаны.
//! Запись — во временный файл <имя>.tmp и rename (атомарно: часть либо целая, либо её нет). Битая часть (нет «#end»,
//! не сходится число строк или FNV) при --resume считается отсутствующей и пересчитывается.
//! Кто вызывает: replay/sched.rs, replay/assemble.rs.
//! От чего зависит: serde_json, replay/row.rs.
//! Настройки: нет.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::row::Row;

/// Сводка части или источника: строк, первый и последний id.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub rows: u64,
    pub first: Option<String>,
    pub last: Option<String>,
}

/// Хвост части.
#[derive(Serialize, Deserialize)]
struct End {
    rows: u64,
    fnv: String,
    first: Option<String>,
    last: Option<String>,
}

/// Отметка «источник готов»: id источника, частей, строк.
#[derive(Serialize, Deserialize)]
pub struct Done {
    pub id: String,
    pub parts: usize,
    pub rows: u64,
}

/// FNV-1a 64 (детерминированная сумма; не криптография). Ошибок нет.
pub fn fnv(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Имя источника в папке: «s» + FNV id (id может содержать любые символы). Ошибок нет.
pub fn name(id: &str) -> String {
    format!("s{:016x}", fnv(id.as_bytes()))
}

/// Путь части. Ошибок нет.
pub fn part_path(dir: &Path, name: &str, part: usize) -> PathBuf {
    dir.join(format!("{name}.p{part:06}.jsonl"))
}

/// Путь отметки «готов». Ошибок нет.
pub fn done_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.done"))
}

/// Что делает: атомарная запись файла (tmp + sync + rename). Ошибки: текст ввода-вывода.
pub fn write_atomic(path: &Path, body: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(body)
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Что делает: записать часть. Принимает: путь, строки (сортируются по id устойчиво). Возвращает: сводку части.
/// Ошибки: текст ввода-вывода.
pub fn write_part(path: &Path, mut rows: Vec<Row>) -> Result<Info, String> {
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    let mut body = String::new();
    for r in &rows {
        // Как row::text: сериализация своих типов не падает; упавшая строка пропускается.
        if let Ok(j) = serde_json::to_string(r) {
            body.push_str(&j);
            body.push('\n');
        }
    }
    let info = Info {
        rows: body.lines().count() as u64,
        first: rows.first().map(|r| r.id.clone()),
        last: rows.last().map(|r| r.id.clone()),
    };
    let end = End {
        rows: info.rows,
        fnv: format!("{:016x}", fnv(body.as_bytes())),
        first: info.first.clone(),
        last: info.last.clone(),
    };
    let end = serde_json::to_string(&end).map_err(|e| e.to_string())?;
    body.push_str(&format!("#end {end}\n"));
    write_atomic(path, body.as_bytes())?;
    Ok(info)
}

/// Что делает: проверить часть. Принимает: путь. Возвращает: сводку; None — нет файла или часть битая. Ошибок нет.
pub fn check_part(path: &Path) -> Option<Info> {
    let text = std::fs::read_to_string(path).ok()?;
    let body = text.strip_suffix('\n')?;
    let (body, end) = match body.rfind('\n') {
        Some(k) => (&text[..k + 1], &body[k + 1..]),
        None => ("", body),
    };
    let end: End = serde_json::from_str(end.strip_prefix("#end ")?).ok()?;
    let ok = end.rows == body.lines().count() as u64
        && end.fnv == format!("{:016x}", fnv(body.as_bytes()));
    ok.then_some(Info {
        rows: end.rows,
        first: end.first,
        last: end.last,
    })
}

/// Что делает: строки результата части (без хвоста). Принимает: путь. Ошибки: текст чтения.
pub fn part_lines(path: &Path) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text
        .lines()
        .filter(|l| !l.starts_with("#end "))
        .map(str::to_string)
        .collect())
}

/// Что делает: отметка «готов»; None — нет или не читается. Ошибок нет.
pub fn read_done(path: &Path) -> Option<Done> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Что делает: подготовить папку. Принимает: папку, манифест (JSON), resume. Ошибки: текст — папка не пуста без
/// --resume, манифест другой при --resume, ввод-вывод.
pub fn prepare(dir: &Path, manifest: &serde_json::Value, resume: bool) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mp = dir.join("manifest.json");
    let has = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .next()
        .is_some();
    if resume && mp.exists() {
        let old: serde_json::Value = std::fs::read_to_string(&mp)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .ok_or("manifest.json не читается")?;
        if &old != manifest {
            return Err(format!(
                "--resume: параметры прогона другие (было {old}, сейчас {manifest})"
            ));
        }
        return Ok(());
    }
    if has && !resume {
        return Err(format!(
            "{} не пуста — продолжить: --resume, иначе пустая папка",
            dir.display()
        ));
    }
    write_atomic(&mp, manifest.to_string().as_bytes())
}
