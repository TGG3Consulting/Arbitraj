//! Файл: storage/raw_clean.rs
//! Что делает: уборка сырого журнала по сроку (решение владельца 03.12.2026): удаляет ЗАКРЫТЫЕ файлы
//! <data-dir>/raw/<площадка>/<время начала, unix мс>.jsonl.zst старше raw.keep_days. Открытый сейчас файл записи
//! каждой площадки (список RawLog::files) не трогается никогда; файлы с другим именем — тоже (не наши).
//! Возраст — по времени из имени файла (его пишет raw_log.rs open: время начала файла), а не по mtime: имя задаёт
//! сам код и оно не меняется при копировании, восстановлении из резервной копии или чтении, лишнего вызова к диску
//! нет. Закрытый файл содержит данные не позже начала следующего, поэтому удаляемые данные моложе срока не более
//! чем на один период raw.rotate_s.
//! Проход — при запуске и раз в raw.cleanup_s отдельной задачей tokio; обход и удаление — в spawn_blocking: поток
//! записи raw и сделки уборку не ждут. Итог прохода (файлов и байт удалено) — запись журнала raw.cleanup, сбои —
//! raw.cleanup уровня «предупреждение»; паники нет.
//! Кто вызывает: main.rs — один раз при запуске (start).
//! От чего зависит: storage/raw_log.rs (папка и список открытых файлов), storage/journal.rs, settings.
//! Настройки: raw.keep_days, raw.cleanup_s (обе необязательные: любая не задана — уборки нет, как раньше).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::journal::{Journal, Level};
use super::raw_log::RawLog;
use crate::settings::read::At;
use crate::settings::store::Store;

/// Итог одного прохода уборки.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Swept {
    /// Сколько файлов удалено.
    pub files: u64,
    /// Сколько байт они занимали.
    pub bytes: u64,
    /// Файлы, которые удалить не удалось (путь и причина).
    pub errors: Vec<String>,
}

/// Что делает: запускает задачу уборки. Принимает: сырой журнал (папка, открытые файлы), настройки, журнал.
/// Возвращает: ничего. Ошибок нет — сбои в журнал.
pub fn start(raw: &RawLog, settings: Store, journal: Journal) {
    let (dir, open) = raw.files();
    tokio::spawn(run(dir, open, settings, journal));
}

/// Задача уборки: проход сразу и раз в raw.cleanup_s; настройки не заданы — ждёт их изменения.
async fn run(dir: PathBuf, open: Arc<Mutex<HashSet<PathBuf>>>, settings: Store, journal: Journal) {
    let mut changes = settings.subscribe();
    loop {
        let keep = settings.integer("raw.keep_days", At::default()).ok();
        let every = settings.integer("raw.cleanup_s", At::default()).ok();
        let wait = match (keep, every) {
            (Some(keep), Some(every)) => {
                pass_logged(&dir, &open, keep, &journal).await;
                Some(Duration::from_secs(every.max(1)))
            }
            _ => None,
        };
        // Ждём срок или изменение raw.keep_days / raw.cleanup_s (новое значение — проход сразу).
        let changed = async {
            loop {
                match changes.recv().await {
                    Ok(c) if c.name == "raw.keep_days" || c.name == "raw.cleanup_s" => return true,
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
                }
            }
        };
        match wait {
            Some(w) => {
                let alive = tokio::select! {
                    _ = tokio::time::sleep(w) => true,
                    c = changed => c,
                };
                if !alive {
                    tokio::time::sleep(w).await; // канал изменений закрыт — дальше только по сроку
                }
            }
            None => {
                if !changed.await {
                    return; // уборка выключена, и настройки больше не меняются (канал закрыт)
                }
            }
        }
    }
}

/// Один проход в spawn_blocking и запись итога в журнал. Ошибок нет.
async fn pass_logged(
    dir: &Path,
    open: &Arc<Mutex<HashSet<PathBuf>>>,
    keep: u64,
    journal: &Journal,
) {
    let (d, o) = (dir.to_path_buf(), open.clone());
    let now = chrono::Utc::now().timestamp_millis();
    let res = tokio::task::spawn_blocking(move || pass(&d, Some(keep), now, &o)).await;
    let (level, text, data) = match res {
        Ok(Ok(Some(s))) if s.errors.is_empty() && s.files == 0 => return,
        Ok(Ok(Some(s))) => (
            if s.errors.is_empty() {
                Level::Info
            } else {
                Level::Warn
            },
            format!(
                "Уборка сырого журнала (raw.keep_days = {keep}): удалено файлов {}, байт {}{}",
                s.files,
                s.bytes,
                if s.errors.is_empty() {
                    String::new()
                } else {
                    format!("; не удалено {}", s.errors.len())
                }
            ),
            Some(
                json!({ "files": s.files, "bytes": s.bytes, "keep_days": keep, "errors": s.errors }),
            ),
        ),
        Ok(Ok(None)) => return,
        Ok(Err(e)) => (
            Level::Warn,
            format!(
                "Уборка сырого журнала: папка {} не читается: {e}",
                dir.display()
            ),
            None,
        ),
        Err(e) => (
            Level::Warn,
            format!("Уборка сырого журнала прервана: {e}"),
            None,
        ),
    };
    let _ = journal.write(level, "raw.cleanup", None, text, data).await;
}

/// Что делает: один проход уборки (блокирующий — вызывать из spawn_blocking или потока).
/// Принимает: папку <data-dir>/raw, срок в днях (None — raw.keep_days не задана), текущее время (unix мс),
/// список открытых файлов записи.
/// Возвращает: None — срок не задан, ничего не тронуто; Some — итог (файлы и байты, неудачи по файлам).
/// Ошибки: папка raw не читается (её нет — не ошибка, итог пустой).
pub fn pass(
    dir: &Path,
    keep_days: Option<u64>,
    now_ms: i64,
    open: &Mutex<HashSet<PathBuf>>,
) -> std::io::Result<Option<Swept>> {
    let Some(keep) = keep_days else {
        return Ok(None);
    };
    let cutoff = now_ms.saturating_sub((keep as i64).saturating_mul(86_400_000));
    let mut out = Swept::default();
    let venues = match std::fs::read_dir(dir) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Some(out)),
        Err(e) => return Err(e),
    };
    for venue in venues.flatten() {
        let Ok(files) = std::fs::read_dir(venue.path()) else {
            continue; // не папка площадки
        };
        for f in files.flatten() {
            let path = f.path();
            let Some(started) = started_ms(&path) else {
                continue; // имя не по формату raw_log.rs — не наш файл
            };
            if started >= cutoff {
                continue;
            }
            // Открыт потоком записи — не трогаем; список не читается — не удаляем ничего (безопасно).
            match open.lock() {
                Ok(set) if !set.contains(&path) => {}
                _ => continue,
            }
            let size = f.metadata().map(|m| m.len()).unwrap_or(0);
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    out.files += 1;
                    out.bytes += size;
                }
                Err(e) => out.errors.push(format!("{}: {e}", path.display())),
            }
        }
    }
    Ok(Some(out))
}

/// Что делает: время начала файла из имени «<unix мс>.jsonl.zst» (формат raw_log.rs open).
/// Возвращает: None — имя не по формату. Ошибок нет.
fn started_ms(path: &Path) -> Option<i64> {
    path.file_name()?
        .to_str()?
        .strip_suffix(".jsonl.zst")?
        .parse()
        .ok()
}
