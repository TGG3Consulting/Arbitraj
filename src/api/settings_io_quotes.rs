//! Файл: api/settings_io_quotes.rs
//! Что делает: решение 770 — валюты биржи при импорте файла настроек. Файлы прежних сборок знают только venue.quote_asset:
//! • у биржи в базе списка валют не было — как раньше;
//! • список есть или был — venue.quote_asset не меняется (она хранит смысл старых записей), список становится из одной валюты
//!   файла;
//! • в файле есть и список — действует он; venue.quote_asset файла берётся, только если у биржи её не было.
//!
//! Список — раньше коэффициентов (order): коэффициент принимается только у валюты списка; лишние строки пропускаются, годные
//! принимаются. Служебная отметка (её отдаёт экспорт прежней сборки) пропускается. Что поменялось — в report.notes.
//! Кто вызывает: api/settings_io_apply.rs (apply). От чего зависит: settings/venue_quotes.rs, api/settings_io_fmt.rs (Entry).
//! Настройки: venue.quote_asset, venue.quote_list, venue.quote_k [биржа].

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::core::types::VenueId;
use crate::settings::store::Store;
use crate::settings::value::Scope;
use crate::settings::venue_quotes::{FIXED, K, KEY, LIST, fixed, own, split_k};

use super::settings_io_fmt::Entry;

/// Что делает: порядок записей файла — списки валют и коэффициенты в конец, остальное как в файле. Ошибок нет.
pub fn order(entries: &mut [Entry]) {
    entries.sort_by_key(|e| match e.name.as_str() {
        LIST => 1,
        K => 2,
        _ => 0,
    });
}

/// Области, у которых в файле есть список валют. Ошибок нет.
pub fn listed(entries: &[Entry]) -> HashSet<String> {
    entries.iter().filter(|e| e.name == LIST).map(|e| e.scope.clone()).collect()
}

/// Что записать вместо записи файла.
pub enum Take {
    /// Как в файле.
    Same,
    /// Другая настройка и значение; строка отчёта.
    Other(&'static str, Value, String),
    /// Ничего; строка отчёта.
    Skip(String),
}

/// Что делает: правила шапки. Принимает: хранилище, запись файла (имя, область, значение), есть ли в
/// файле список этой биржи. Возвращает: Take. Ошибок нет: неверное значение откажет Store::set.
pub fn take(s: &Store, name: &str, scope: &Scope, value: &Value, listed: bool) -> Take {
    if name == FIXED {
        return Take::Skip(format!("{FIXED}: служебная отметка бота — из файла не берётся"));
    }
    if let (K, Scope::Venue(id)) = (name, scope) {
        let Some((good, extra)) = split_k(s, id, value).filter(|x| !x.1.is_empty()) else { return Take::Same };
        let note = format!("{K} у {id}: {} пропущены — таких валют нет в списке биржи", extra.join(", "));
        return if good == json!([]) { Take::Skip(note) } else { Take::Other(K, good, note) };
    }
    let (KEY, Scope::Venue(id), Some(new)) = (name, scope, value.as_str().map(str::trim)) else {
        return Take::Same;
    };
    let now = own(s, &VenueId(id.clone()));
    if listed {
        return match now {
            Some(old) if old != new => Take::Skip(format!("{KEY} у {id}: осталась {old} — валюты биржи берутся из списка файла")),
            _ => Take::Same,
        };
    }
    // Списка не было или файл возвращает основную валюту, сменённую после отката.
    let main = fixed(s, id);
    if main.is_none() || main.as_deref() == Some(new) && now != main {
        return Take::Same;
    }
    let note = format!("{LIST} у {id}: теперь одна валюта {new} (в файле только {KEY}); {KEY} не менялась");
    Take::Other(LIST, json!([new]), note)
}
