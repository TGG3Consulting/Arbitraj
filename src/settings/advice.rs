//! Файл: settings/advice.rs
//! Что делает: решение 604 — «Первый запуск» рядом с советом показывает, что задано сейчас. Для строк с готовым
//! значением и областью предзаполнения (config/first_run.toml, config/first_run_dex.json) читает значение, заданное
//! ИМЕННО в этой области (без подстановки из других), и сравнивает с советом по виду настройки: число 1 и 1.0, регистр
//! адреса и хеша 0x…, лишние пробелы, косая черта в конце адреса сайта — не отличие. Порядок списка — отдельный признак
//! Diff::Order: для большинства списков он не важен, но есть позиционные (ryze.pools, dex.proxy_implementations), поэтому
//! он виден, а не скрыт. Вид и модуль, записанные ботом после размещения (решения 704, 705), — не отличие (placed); основная валюта биржи,
//! у которой был список валют (решение 770), — тоже: изменить её уже нельзя. Деньги и риск (money.*, risk.*) не показываются — признак hidden. Имени нет в каталоге — строку
//! не предзаполнить. Адрес сайта или узла, который отличается от совета, показывается без пути и
//! параметров: в них бывает ключ провайдера; совпал с советом — целиком. Узел не читает, ничего не пишет.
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
            r.diff = if placed(store, &scope, &r.name) || fixed_currency(store, &scope, &r.name, &now) { None } else { diff(def, &scope, &now, advice) };
            r.current = Some(shown(&now, r.diff == Some(Diff::Value)));
        }
    }
}

/// Решение 707 (Н3): вид DEX до размещения модуля (в совете) → вид, который бот записал после размещения (exec/module/code.rs SPECS).
pub const PLACED: [(&str, &str); 2] = [("ethervista_native", "ethervista_v5"), ("ring_few_v2", "ring_few_v5")];

/// Вид и dex.router DEX, у которой бот разместил модуль, — не отличие от совета: «Заполнить отличающиеся» откатило бы модуль. Ошибок нет.
fn placed(store: &Store, scope: &Scope, name: &str) -> bool {
    matches!((name, scope), ("dex.kind" | "dex.router", Scope::Dex(_)))
        && store.get_exact("dex.kind", scope).is_some_and(|k| PLACED.iter().any(|(_, after)| k == *after))
}

/// Решение 770: основная валюта биржи, у которой был список, — менять её уже нельзя. Разошлась с отметкой — это отличие. Ошибок нет.
fn fixed_currency(store: &Store, scope: &Scope, name: &str, now: &Value) -> bool {
    matches!(scope, Scope::Venue(id) if name == super::venue_quotes::KEY
        && super::venue_quotes::fixed(store, id).as_deref() == now.as_str() && now.is_string())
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

/// Значение текстом, как в таблице: список через запятую, да / нет; `own` — своё, не совет: адреса без пути (host).
/// Ошибок нет.
fn shown(v: &Value, own: bool) -> String {
    let text = |s: &str| if own { s.split(' ').map(host).collect::<Vec<_>>().join(" ") } else { s.to_string() };
    match v {
        Value::String(s) => text(s),
        Value::Bool(true) => "да".into(),
        Value::Bool(false) => "нет".into(),
        Value::Array(a) if a.iter().all(Value::is_string) => a.iter().filter_map(Value::as_str).map(text).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

/// Адрес «схема://…» → схема и хост с портом; было что-то ещё (путь, параметры, логин) — с пометкой. Не адрес — как есть.
/// Ошибок нет: адрес не разобрался — скрыт целиком.
fn host(word: &str) -> String {
    if !word.contains("://") {
        return word.to_string();
    }
    let Some((u, h)) = reqwest::Url::parse(word).ok().and_then(|u| u.host_str().map(str::to_string).map(|h| (u, h))) else {
        return "(адрес скрыт)".into();
    };
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    let bare = matches!(u.path(), "" | "/") && u.query().is_none() && u.fragment().is_none() && u.username().is_empty() && u.password().is_none();
    format!("{}://{h}{port}{}", u.scheme(), if bare { "" } else { "/… (остальное скрыто)" })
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
