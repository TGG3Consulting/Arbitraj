//! Файл: api/settings_io_apply.rs
//! Что делает: применение записей файла импорта настроек (POST /api/settings/import) поштучно через Store::set (автор
//! «import») — вынесено из api/settings_io.rs без изменения поведения, плюс решение 537: ключи области «DEX» без «@» в
//! новой базе.
//! Решение 537. Ключ области «DEX» без «@» в файле — ключ старой базы (живая база BSC): там он принадлежит площадке
//! записей без сети (bsc_dex, venues/bsc_dex/ctx_place.rs BSC_ID — всегда в составе процесса старой базы, суффикса у неё
//! нет, settings/dex_key.rs suffix). В новой базе такой ключ не читается (решение 532: суффикс всегда «@» + dex.chain).
//! Поэтому в новой базе импорт пишет его как «id@<dex.chain площадки записей без сети>»: dex.chain берётся из того же
//! файла (область этой площадки, затем «вся система»), иначе — уже записанная в базе (те же области). Сеть не
//! определяется или ключ с ней не проходит правило записи (scope.rs check_dex_id) — запись не применяется, причина в
//! отчёте импорта (не молча). Ключи с «@», другие области и вся старая база — как раньше, байт в байт.
//! Секреты (секция [secrets]) сюда не приходят — их ставит api/settings_io.rs; значения в причины не попадают.
//! Кто вызывает: api/settings_io.rs (import), тесты tests/settings_import_537.rs.
//! От чего зависит: api/settings_io.rs (Report), api/settings_io_fmt.rs (Entry, toml_to_json), settings (Store, Scope,
//! check_dex_id, SetError), venues/bsc_dex/ctx_place.rs (BSC_ID).
//! Настройки: dex.chain [площадка DEX / вся система] — только читает (файл или база); пишет все обычные настройки.

use std::collections::HashMap;

use crate::settings::scope::check_dex_id;
use crate::settings::store::{SetError, Store};
use crate::settings::value::Scope;
use crate::storage::db::DbError;
use crate::venues::bsc_dex::ctx::BSC_ID;

use super::settings_io::Report;
use super::settings_io_fmt::{Entry, toml_to_json};

/// Кто меняет настройки при импорте (в журнал изменений). Отличает импорт от правок через форму.
pub const AUTHOR: &str = "import";

/// Настройка сети площадки DEX.
const CHAIN: &str = "dex.chain";

/// Что делает: значения dex.chain из файла импорта по ключу области («venue:bsc_dex», «global»); пустые и не строки
/// не берутся. Принимает: записи файла. Возвращает: область → сеть без пробелов по краям. Ошибок нет.
pub fn chains(entries: &[Entry]) -> HashMap<String, String> {
    entries
        .iter()
        .filter(|e| e.name == CHAIN)
        .filter_map(|e| {
            let net = e.value.as_str()?.trim();
            (!net.is_empty()).then(|| (e.scope.clone(), net.to_string()))
        })
        .collect()
}

/// Что делает: область записи файла. Старая база, не «DEX» или ключ уже с «@» — Scope::from_key как есть. Новая база и
/// ключ «DEX» без «@» — «id@сеть» площадки записей без сети старой базы (правило — шапка файла).
/// Принимает: хранилище, ключ области из файла, dex.chain из файла (chains). Возвращает: область для записи.
/// Ошибки: текст причины — неизвестная область (как раньше); сеть площадки не определить; ключ с сетью не проходит
/// правило записи.
pub fn scope_in(s: &Store, key: &str, file: &HashMap<String, String>) -> Result<Scope, String> {
    let scope = Scope::from_key(key).ok_or_else(|| format!("неизвестная область «{key}»"))?;
    let bare = match &scope {
        Scope::Dex(id) if !s.legacy_base() && !id.contains('@') => Some(id.clone()),
        _ => None,
    };
    let Some(id) = bare else {
        return Ok(scope);
    };
    let Some(net) = owner_chain(s, file) else {
        return Err(format!(
            "ключ «{id}» области «DEX» без сети: новая база — сети по умолчанию нет (решение 532), ключ без «@» — \
             ключ площадки записей без сети старой базы {BSC_ID}, а её {CHAIN} не задана ни в файле импорта, ни в \
             базе — задайте {CHAIN} у {BSC_ID} и повторите импорт (решение 537)"
        ));
    };
    let with = format!("{id}@{net}");
    check_dex_id(&with).map_err(|e| format!("ключ «{id}» → «{with}» (решение 537): {e}"))?;
    Ok(Scope::Dex(with))
}

/// Что делает: dex.chain площадки записей без сети: файл (её область, затем «вся система»), иначе база (те же
/// области). Принимает: хранилище, dex.chain из файла. Возвращает: сеть или None — нигде не задана. Ошибок нет.
fn owner_chain(s: &Store, file: &HashMap<String, String>) -> Option<String> {
    let venue = Scope::Venue(BSC_ID.to_string());
    for scope in [venue, Scope::Global] {
        if let Some(net) = file.get(&scope.to_key()) {
            return Some(net.clone());
        }
        let stored = s.get_exact(CHAIN, &scope);
        if let Some(net) = stored.as_ref().and_then(|v| v.as_str()).map(str::trim)
            && !net.is_empty()
        {
            return Some(net.to_string());
        }
    }
    None
}

/// Что делает: применяет записи файла поштучно через Store::set (автор «import»): негодные — в отчёт с причиной.
/// В отчёте применённых — область, в которую записано (у ключа «DEX» новой базы — с «@сеть», решение 537).
/// Принимает: хранилище, записи файла, отчёт. Возвращает: Ok — все записи пройдены.
/// Ошибки: сбой базы при записи — останавливает импорт (не вина записи).
pub async fn apply(s: &Store, entries: Vec<Entry>, report: &mut Report) -> Result<(), DbError> {
    let file = chains(&entries);
    for e in entries {
        let scope = match scope_in(s, &e.scope, &file) {
            Ok(sc) => sc,
            Err(reason) => {
                report.fail(&e.name, &e.scope, reason);
                continue;
            }
        };
        let value = match toml_to_json(&e.value) {
            Ok(v) => v,
            Err(reason) => {
                report.fail(&e.name, &e.scope, reason);
                continue;
            }
        };
        let written = scope.to_key();
        match s.set(&e.name, scope, Some(value), AUTHOR).await {
            Ok(_) => report.ok(&e.name, &written),
            Err(SetError::Db(err)) => return Err(err),
            Err(err) => report.fail(&e.name, &e.scope, err.to_string()),
        }
    }
    Ok(())
}
