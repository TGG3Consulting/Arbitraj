//! Файл: api/settings_io_venues.rs
//! Что делает: решение 537 — dex.venues при импорте файла старой базы (fmt::File.new_base = нет) в новую базу. В старой
//! базе dex.venues — площадки СВЕРХ bsc_dex (она всегда в составе, решение 516 п. 9; venues/bsc_dex/dex_venues.rs all),
//! в новой — полный список (решение 531). Смысл файла сохраняется: список файла — bsc_dex в начало, если её нет
//! (venues_in); записи в файле нет — в новой базе создаётся ["bsc_dex"], а заданная не перетирается — bsc_dex в начало
//! (venues_absent). Строка — в report.notes (ответ импорта, экран «Импорт/экспорт», журнал settings.import).
//! Кто вызывает: api/settings_io_apply.rs (apply), тесты tests/settings_import_537_venues.rs.
//! От чего зависит: api/settings_io.rs (Report), settings (Store, Scope, SetError), venues/bsc_dex (BSC_ID,
//! dex_venues::SETTING).
//! Настройки: dex.venues [вся система] — читает и пишет (автор «import»).

use serde_json::Value;

use crate::settings::store::{SetError, Store};
use crate::settings::value::Scope;
use crate::storage::db::DbError;
use crate::venues::bsc_dex::ctx::BSC_ID;
use crate::venues::bsc_dex::dex_venues::SETTING as VENUES;

use super::settings_io::Report;
use super::settings_io_apply::AUTHOR;

/// Что делает: решение 537 — dex.venues в старой базе — площадки СВЕРХ bsc_dex (она всегда в составе), в новой —
/// полный список (venues/bsc_dex/dex_venues.rs all, решение 531). Файл старой базы в новой базе: bsc_dex — в начало
/// списка, если её нет (смысл файла сохраняется). Другое (не dex.venues «вся система», не список, файл новой базы,
/// старая база) — как есть. Принимает: имя, область, значение, файл ли старой базы в новой базе.
/// Возвращает: значение для записи и строку отчёта, если список дополнен. Ошибок нет: неверный вид — откажет Store::set.
pub fn venues_in(
    name: &str,
    scope: &Scope,
    value: Value,
    old_file: bool,
) -> (Value, Option<String>) {
    let Some(list) = value.as_array() else {
        return (value, None);
    };
    let skip = !old_file || name != VENUES || *scope != Scope::Global;
    if skip
        || list
            .iter()
            .any(|v| v.as_str().map(str::trim) == Some(BSC_ID))
    {
        return (value, None);
    }
    let mut full = vec![Value::String(BSC_ID.to_string())];
    full.extend(list.iter().cloned());
    let note = format!("{VENUES}: добавлена {BSC_ID} (файл старой базы)");
    (Value::Array(full), Some(note))
}

/// Что делает: решение 537 — в файле старой базы записи dex.venues нет: там это «только bsc_dex» (516 п. 9). В новой
/// базе dex.venues не задана — создаётся ["bsc_dex"]; задана — не перетирается, bsc_dex — в начало, если её нет
/// (venues_in). Строка — в report.notes. Принимает: хранилище, отчёт. Ошибки: сбой базы.
pub async fn venues_absent(s: &Store, report: &mut Report) -> Result<(), DbError> {
    let (value, note) = match s.get_exact(VENUES, &Scope::Global) {
        None => {
            let note = format!("{VENUES}: создана со значением [\"{BSC_ID}\"] (файл старой базы)");
            (Value::Array(vec![Value::String(BSC_ID.into())]), Some(note))
        }
        Some(v) => venues_in(VENUES, &Scope::Global, v, true),
    };
    let (Some(note), key) = (note, Scope::Global.to_key()) else {
        return Ok(());
    };
    match s.set(VENUES, Scope::Global, Some(value), AUTHOR).await {
        Ok(_) => {
            report.ok(VENUES, &key);
            report.notes.push(note);
        }
        Err(SetError::Db(e)) => return Err(e),
        Err(e) => report.fail(VENUES, &key, e.to_string()),
    }
    Ok(())
}
