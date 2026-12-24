//! Файл: tests/cex_public_common/mod.rs
//! Что делает: чтение записи биржи по имени файла: сначала файл по данному пути (прежние папки cex_samples_*), иначе — <имя>.gz из
//! последней папки публичных ответов tests/data/cex_public_<дата> (tools/public_record/cex_public.py, без ключей).
//! Кто вызывает: tests/*_real_data.rs, тесты окон и коридоров. От чего зависит: flate2. Ошибки: файла нет нигде — io::Error.
#![allow(dead_code)]

use std::io::Read;
use std::path::Path;

/// Текст записи. Принимает: путь или имя файла. Ошибки: файла нет, не gzip, не UTF-8.
pub fn read(path: impl AsRef<Path>) -> std::io::Result<String> {
    let path = path.as_ref();
    if path.exists() {
        return std::fs::read_to_string(path);
    }
    let mut dirs: Vec<_> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data"))?
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("cex_public_")))
        .collect();
    dirs.sort();
    let none = || std::io::Error::other(format!("нет записи {}", path.display()));
    let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(none)?;
    let file = std::fs::File::open(dirs.pop().ok_or_else(none)?.join(format!("{name}.gz"))).map_err(|_| none())?;
    let mut out = String::new();
    flate2::read::GzDecoder::new(file).read_to_string(&mut out)?;
    Ok(out)
}
