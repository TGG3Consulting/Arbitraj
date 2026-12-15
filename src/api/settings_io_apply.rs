//! Файл: api/settings_io_apply.rs
//! Что делает: применение записей файла импорта настроек (POST /api/settings/import) поштучно через Store::set (автор
//! «import») — вынесено из api/settings_io.rs без изменения поведения, плюс решение 537: ключи без сети в новой базе.
//! Решение 537. Ключ без сети в файле — ключ старой базы (живая база BSC): записи без сети — сеть площадки записей без
//! сети bsc_dex (venues/bsc_dex/ctx_place.rs BSC_ID — всегда в составе старой базы, суффикса ключа «DEX» у неё нет,
//! settings/dex_key.rs suffix; решение 516 п. 9). В новой базе сеть указана всегда (решение 532), такие ключи не
//! читаются: область «DEX» — суффикс площадки «@» + dex.chain (dex_key.rs suffix_in); область «монета» — ядро читает
//! по core/coin_key.rs scope_id («0x…@сеть»). Поэтому в новой базе импорт пишет «id@<dex.chain площадки записей без
//! сети>»: ключ «DEX» без «@» и адрес монеты «0x…» (кроме COIN_PLAIN — их адаптер биржи читает без сети). dex.chain
//! берётся из того же файла (область этой площадки, затем «вся система»), иначе — уже записанная в базе (те же
//! области). Сеть не определяется или ключ «DEX» с ней не проходит правило записи (scope.rs check_dex_id) — запись не
//! применяется, причина в отчёте импорта (не молча). Тикерные id монет (старые, решение 211 — запасное чтение по тикеру
//! core/blacklist.rs manual), другие области (площадка, событие, канал, «площадка + тип» — без сети) и вся старая
//! база — как раньше, байт в байт.
//! dex.venues файла старой базы (fmt::File.new_base = нет) в новой базе — bsc_dex в начало списка (venues_in).
//! Секреты (секция [secrets]) сюда не приходят — их ставит api/settings_io.rs; значения в причины не попадают.
//! Кто вызывает: api/settings_io.rs (import), тесты tests/settings_import_537.rs.
//! От чего зависит: api/settings_io.rs (Report), api/settings_io_fmt.rs (Entry, toml_to_json), settings (Store, Scope,
//! check_dex_id, is_address_id, SetError), venues/bsc_dex/ctx_place.rs (BSC_ID), venues/bingx/symbols_qty.rs (SETTING).
//! Настройки: dex.chain [площадка DEX / вся система] — только читает (файл или база); dex.venues — дополняет (выше);
//! пишет все обычные настройки.

use std::collections::HashMap;

use serde_json::Value;

use crate::settings::scope::{check_dex_id, is_address_id};
use crate::settings::store::{SetError, Store};
use crate::settings::value::Scope;
use crate::storage::db::DbError;
use crate::venues::bsc_dex::ctx::BSC_ID;
use crate::venues::bsc_dex::dex_venues::SETTING as VENUES;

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

/// Настройки области «монета», которые читает адаптер биржи по адресу БЕЗ сети (монета биржи одна на все сети):
/// venue.ignore_deprecated_qty — venues/bingx/symbols_qty.rs ignored, coin_id без сети. Их ключи не меняются.
/// Остальные настройки «монеты» (coin.*, profit.price_move_k, transfer.*) ядро читает по coin_key::scope_id — в новой
/// базе «0x…@сеть». Сторож — tests/settings_import_537.rs (новая настройка «монеты» требует решения здесь).
pub const COIN_PLAIN: &[&str] = &[crate::venues::bingx::symbols_qty::SETTING];

/// Что делает: id без сети, который в новой базе надо записать с «@сеть» (правило — шапка файла): «DEX» без «@»;
/// «монета» — адрес «0x…» (решение 211; «0x…@сеть» адресом не считается) у настройки не из COIN_PLAIN. Тикерные id
/// монет — как есть (их читает запасное чтение по тикеру, core/blacklist.rs manual). Старая база — None.
/// Принимает: имя настройки, область, старая ли база. Ошибок нет.
fn bare(name: &str, scope: &Scope, legacy: bool) -> Option<String> {
    match scope {
        _ if legacy => None,
        Scope::Dex(id) if !id.contains('@') => Some(id.clone()),
        Scope::Coin(id) if is_address_id(id) && !COIN_PLAIN.contains(&name) => Some(id.clone()),
        _ => None,
    }
}

/// Что делает: область записи файла. Старая база или id уже с сетью / не требует её — Scope::from_key как есть.
/// Новая база: ключ «DEX» без «@» и адрес монеты — «id@сеть» площадки записей без сети старой базы (шапка файла).
/// Принимает: хранилище, имя настройки, ключ области из файла, dex.chain из файла (chains). Возвращает: область.
/// Ошибки: текст причины — неизвестная область (как раньше); сеть площадки не определить; ключ «DEX» с сетью не
/// проходит правило записи.
pub fn scope_in(
    s: &Store,
    name: &str,
    key: &str,
    file: &HashMap<String, String>,
) -> Result<Scope, String> {
    let scope = Scope::from_key(key).ok_or_else(|| format!("неизвестная область «{key}»"))?;
    let Some(id) = bare(name, &scope, s.legacy_base()) else {
        return Ok(scope);
    };
    let Some(net) = owner_chain(s, file) else {
        return Err(format!(
            "ключ «{key}» без сети: новая база — сети по умолчанию нет (решение 532), ключ без сети — ключ сети \
             записей без сети старой базы (площадка {BSC_ID}), а её {CHAIN} не задана ни в файле импорта, ни в \
             базе — задайте {CHAIN} у {BSC_ID} и повторите импорт (решение 537)"
        ));
    };
    if matches!(scope, Scope::Dex(_)) {
        let with = format!("{id}@{net}");
        check_dex_id(&with).map_err(|e| format!("ключ «{key}» → «{with}» (решение 537): {e}"))?;
        return Ok(Scope::Dex(with));
    }
    // Как coin_key::scope_id: адрес строчными (решение 211, «{a:#x}»), затем «@сеть» (coin_id_in).
    Ok(Scope::Coin(format!("{}@{net}", id.to_ascii_lowercase())))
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
/// dex.venues файла старой базы в новой базе — с bsc_dex в начале (venues_in), строка — в report.notes.
/// Принимает: хранилище, записи файла, выгружен ли файл из новой базы (fmt::File.new_base), отчёт.
/// Возвращает: Ok — все записи пройдены. Ошибки: сбой базы при записи — останавливает импорт (не вина записи).
pub async fn apply(
    s: &Store,
    entries: Vec<Entry>,
    from_new: bool,
    report: &mut Report,
) -> Result<(), DbError> {
    let file = chains(&entries);
    for e in entries {
        let scope = match scope_in(s, &e.name, &e.scope, &file) {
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
        let old_file = !s.legacy_base() && !from_new;
        let (value, note) = venues_in(&e.name, &scope, value, old_file);
        let written = scope.to_key();
        match s.set(&e.name, scope, Some(value), AUTHOR).await {
            Ok(_) => {
                report.ok(&e.name, &written);
                report.notes.extend(note);
            }
            Err(SetError::Db(err)) => return Err(err),
            Err(err) => report.fail(&e.name, &e.scope, err.to_string()),
        }
    }
    Ok(())
}

/// Что делает: решение 537 — dex.venues в старой базе — площадки СВЕРХ bsc_dex (она всегда в составе), в новой —
/// полный список (venues/bsc_dex/dex_venues.rs all, решение 531). Файл старой базы в новой базе: bsc_dex — в начало
/// списка, если её нет (смысл файла сохраняется). Другое (не dex.venues «вся система», не список, файл новой базы,
/// старая база) — как есть. Принимает: имя, область, значение, файл ли старой базы в новой базе.
/// Возвращает: значение для записи и строку отчёта, если список дополнен. Ошибок нет: неверный вид — откажет Store::set.
fn venues_in(name: &str, scope: &Scope, value: Value, old_file: bool) -> (Value, Option<String>) {
    let Some(list) = value.as_array() else {
        return (value, None);
    };
    let skip = !old_file || name != VENUES || *scope != Scope::Global;
    if skip || list.iter().any(|v| v.as_str().map(str::trim) == Some(BSC_ID)) {
        return (value, None);
    }
    let mut full = vec![Value::String(BSC_ID.to_string())];
    full.extend(list.iter().cloned());
    let note = format!("{VENUES}: добавлена {BSC_ID} (файл старой базы)");
    (Value::Array(full), Some(note))
}
