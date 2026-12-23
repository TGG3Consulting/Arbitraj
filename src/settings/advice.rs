//! Файл: settings/advice.rs
//! Что делает: решение 602 — «Первый запуск» рядом с советом показывает, что задано сейчас. Для строк с готовым
//! значением и областью предзаполнения (config/first_run.toml, config/first_run_dex.json) читает значение, заданное
//! ИМЕННО в этой области (без подстановки из других), и сравнивает с советом по виду настройки: число 1 и 1.0, регистр
//! адреса и хеша 0x…, лишние пробелы, косая черта в конце адреса сайта — не отличие. Порядок списка — отдельный признак
//! Diff::Order: для большинства списков он не важен, но есть позиционные (ryze.pools, dex.proxy_implementations), поэтому
//! он виден, а не скрыт. Деньги и риск (money.*, risk.*) не показываются — признак hidden. Имени нет в каталоге — строку
//! не предзаполнить. Узел не читает, ничего не пишет.
//! Кто вызывает: api/first_run.rs (table). От чего зависит: settings/{catalog, recommendations, schema, scope, store, value}.rs.
//! Настройки: читает любые из таблицы первого запуска; своих нет.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::recommendations::{Prefill, Section};
use super::schema::{Kind, SettingDef};
use super::scope::Scope;
use super::store::Store;
use super::{catalog, value};

/// Чем заданное значение отличается от совета: само значение или только порядок элементов списка.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Diff {
    Value,
    Order,
}

/// Проставляет строкам таблицы текущее значение и отличие (см. шапку). Ошибок нет.
pub fn fill(store: &Store, sections: &mut [Section]) {
    for r in sections.iter_mut().flat_map(|s| s.rec.iter_mut()) {
        let (Some(advice), Some(scope)) = (r.value.as_deref(), r.prefill.as_ref().and_then(scope_of)) else {
            continue;
        };
        let Some(def) = catalog::find(&r.name) else {
            r.prefill = None;
            continue;
        };
        if hidden(&r.name) {
            r.hidden = true;
        } else if let Some(now) = store.get_exact(&r.name, &scope) {
            r.diff = diff(def, &scope, &now, advice);
            r.current = Some(shown(&now));
        }
    }
}

/// Деньги и риск: значение подбирает владелец, на экране советов текущее не показывается. Ошибок нет.
fn hidden(name: &str) -> bool {
    name.starts_with("money.") || name.starts_with("risk.")
}

/// Область предзаполнения. None — вид без id или неизвестный. Ошибок нет.
fn scope_of(p: &Prefill) -> Option<Scope> {
    match (p.kind.as_str(), &p.id) {
        ("Global", _) => Some(Scope::Global),
        ("Venue", Some(id)) => Some(Scope::Venue(id.clone())),
        ("Dex", Some(id)) => Some(Scope::Dex(id.clone())),
        _ => None,
    }
}

/// Значение текстом, как в таблице: список через запятую, да / нет. Ошибок нет.
fn shown(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "да".into(),
        Value::Bool(false) => "нет".into(),
        Value::Array(a) if a.iter().all(Value::is_string) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

/// Текст совета → значение по виду настройки (как поле редактора, ui/src/components/SettingEditor.svelte). Ошибок нет:
/// не разобралось — текстом, сравнение покажет отличие.
fn parse(kind: Kind, text: &str) -> Value {
    let t = text.trim();
    let other = || Value::String(t.into());
    match kind {
        Kind::Integer => t.parse::<u64>().map(Value::from).unwrap_or_else(|_| other()),
        Kind::Bool => match t {
            "да" | "true" => Value::Bool(true),
            "нет" | "false" => Value::Bool(false),
            _ => other(),
        },
        Kind::TextList | Kind::AddressList => {
            t.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| Value::String(s.into())).collect()
        }
        Kind::TipMatrix => serde_json::from_str(t).unwrap_or_else(|_| other()),
        _ => other(),
    }
}

/// Отличие заданного от совета. None — то же по смыслу. Ошибок нет.
pub fn diff(def: &SettingDef, scope: &Scope, now: &Value, advice: &str) -> Option<Diff> {
    let canon = |v: Value| parts(def.kind, &value::validate(def, scope, &v).unwrap_or(v));
    let (mut a, mut b) = (canon(now.clone()), canon(parse(def.kind, advice)));
    if a == b {
        return None;
    }
    a.sort();
    b.sort();
    Some(if a == b { Diff::Order } else { Diff::Value })
}

/// Значение в сравнимом виде: у списка — элементы, у остальных — одна строка. Ошибок нет.
fn parts(kind: Kind, v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) if matches!(kind, Kind::TextList | Kind::AddressList) => {
            a.iter().map(|x| x.as_str().map_or_else(|| x.to_string(), hex_lower)).collect()
        }
        Value::String(s) => vec![match kind {
            Kind::Decimal => s.parse::<Decimal>().map_or_else(|_| s.clone(), |d| d.normalize().to_string()),
            Kind::Url => reqwest::Url::parse(s).map_or_else(|_| s.clone(), String::from),
            _ => hex_lower(s),
        }],
        other => vec![other.to_string()],
    }
}

/// Слова 0x… (адреса, хеши) — строчными, пробелы — по одному: регистр адреса — только контрольная сумма EIP-55.
/// Остальной текст как есть. Ошибок нет.
fn hex_lower(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(s.len());
    for part in s.split_inclusive(|c: char| !c.is_ascii_alphanumeric()) {
        let word = part.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        let hex = word.strip_prefix("0x").is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
        out.push_str(&if hex { part.to_ascii_lowercase() } else { part.to_string() });
    }
    out
}

#[cfg(test)]
#[path = "advice_tests.rs"]
mod tests;
