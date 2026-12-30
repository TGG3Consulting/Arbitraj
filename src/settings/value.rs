//! Файл: settings/value.rs
//! Что делает: проверка значения настройки по её типу, ограничению, вариантам и верхней границе.
//! Область значения (Scope) — в settings/scope.rs, здесь переэкспортируется для старых путей.
//! Кто вызывает: settings/store.rs при каждой записи; api/settings.rs (разбор области из запроса).
//! От чего зависит: settings/schema.rs, settings/scope.rs, settings/venue_quotes.rs, rust_decimal, reqwest::Url, alloy-primitives.
//! Адреса (Kind::Url): https/wss — любой хост; http/ws — только адрес-петля (решение 121, часть A1).
//! Настройки: нет.

use std::str::FromStr;

use rust_decimal::Decimal;
use serde_json::Value;

use super::schema::{Kind, Limit, SettingDef};
pub use super::scope::Scope;

/// Проверяет значение по описанию настройки.
/// Принимает: описание, область, значение (JSON из интерфейса).
/// Возвращает: Ok(значение в форме хранения) или Err(понятная причина по-русски).
/// Десятичные числа приводятся к строке, чтобы не терять точность.
pub fn validate(def: &SettingDef, scope: &Scope, value: &Value) -> Result<Value, String> {
    if !def.scopes.contains(&scope.kind()) {
        return Err(format!(
            "Настройка {} не задаётся для области {:?}",
            def.name,
            scope.kind()
        ));
    }
    check_scope_id(scope)?;
    // Решение 242: тип направления области должен быть у настройки (SettingDef::dir_kinds).
    if let Scope::VenueDir(id) = scope
        && let Some((_, k)) = super::venue_dir::parse_id(id)
        && !def.dir_kinds.contains(&k)
    {
        return Err(format!(
            "Настройка {} не задаётся для типа направления «{}»",
            def.name,
            k.key()
        ));
    }
    match def.name {
        "dex.indexer_id" => {
            let raw=value.as_str().filter(|s|!s.is_empty() && s.bytes().all(|b|b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b,b'.'|b'-'|b'_')))
                .ok_or("Укажите исходный ID индексатора без суффикса сети: строчные буквы, цифры, точка, дефис или подчёркивание")?;
            return Ok(Value::String(raw.to_string()));
        }
        "telegram.daily_time_utc" => {
            let text = value.as_str().unwrap_or_default().trim();
            super::outbound::utc_time(text).ok_or("Введите время UTC в формате ЧЧ:ММ (00:00–23:59)")?;
            return Ok(Value::String(text.to_owned()));
        }
        "telegram.daily_chat_ids" | "telegram.duty_chat_ids" => {
            return super::outbound::chat_ids(value);
        }
        // Решение 561: строки ТИКЕР=ЧИСЛО с точным 1/ЧИСЛО (settings/ticker_units.rs).
        super::ticker_units::NAME => return super::ticker_units::validate(value),
        _ => {}
    }
    // Решение 770: список валют биржи и строки «ТИКЕР число».
    if let Some(checked) = super::venue_quotes::validate(def.name, value) {
        return checked;
    }
    match def.kind {
        Kind::Decimal => {
            let text = match value {
                Value::String(s) => s.trim().to_string(),
                Value::Number(n) => n.to_string(),
                _ => return Err("Ожидается число".into()),
            };
            let num = Decimal::from_str(&text).map_err(|_| format!("«{text}» — не число"))?;
            check_limit(def.limit, num)?;
            Ok(Value::String(num.normalize().to_string()))
        }
        Kind::Integer => {
            let num = value
                .as_u64()
                .ok_or("Ожидается целое неотрицательное число")?;
            check_limit(def.limit, Decimal::from(num))?;
            match def.max {
                Some(max) if num > max => Err(format!("Значение {num} больше допустимого {max}")),
                _ => Ok(Value::from(num)),
            }
        }
        Kind::Bool => value
            .as_bool()
            .map(Value::from)
            .ok_or_else(|| "Ожидается да или нет".into()),
        Kind::Text => match value.as_str().map(str::trim) {
            Some(s) if !s.is_empty() => Ok(Value::String(s.to_string())),
            _ => Err("Ожидается непустой текст".into()),
        },
        Kind::Url => {
            let s = value.as_str().ok_or("Ожидается адрес")?.trim();
            check_url(s).map(|()| Value::String(s.to_string()))
        }
        Kind::Ip => {
            let s = value.as_str().ok_or("Ожидается IP-адрес")?.trim();
            s.parse::<std::net::IpAddr>()
                .map(|_| Value::String(s.to_string()))
                .map_err(|_| format!("«{s}» — не IP-адрес"))
        }
        Kind::Choice => match value.as_str().map(str::trim) {
            Some(c) if def.choices.contains(&c) => Ok(Value::String(c.to_string())),
            _ => Err(format!(
                "Ожидается один из вариантов: {}",
                def.choices.join(", ")
            )),
        },
        Kind::Address => {
            let s = value.as_str().ok_or("Ожидается адрес 0x…")?.trim();
            let ok = s.len() == 42
                && s.starts_with("0x")
                && s.parse::<alloy_primitives::Address>().is_ok();
            if ok {
                Ok(Value::String(s.to_string()))
            } else {
                Err(format!(
                    "«{s}» — не адрес сети BSC (0x и 40 шестнадцатеричных знаков)"
                ))
            }
        }
        Kind::AddressList => {
            let arr = value.as_array().ok_or("Ожидается список адресов 0x…")?;
            let mut out = Vec::new();
            for v in arr {
                let a = v.as_str().map(str::trim).unwrap_or_default();
                let ok = a.len() == 42
                    && a.starts_with("0x")
                    && a.parse::<alloy_primitives::Address>().is_ok();
                if !ok {
                    return Err(format!(
                        "«{a}» — не адрес сети BSC (0x и 40 шестнадцатеричных знаков)"
                    ));
                }
                if !out.contains(&Value::String(a.to_string())) {
                    out.push(Value::String(a.to_string()));
                }
            }
            Ok(Value::Array(out))
        }
        Kind::TipMatrix => super::tip_matrix::Matrix::parse(value).and_then(|matrix| {
            serde_json::to_value(matrix).map_err(|e| e.to_string())
        }),
        Kind::TextList => {
            let arr = value.as_array().ok_or("Ожидается список")?;
            let items: Option<Vec<Value>> = arr
                .iter()
                .map(|v| v.as_str().map(|s| Value::String(s.trim().to_string())))
                .collect();
            items
                .map(Value::Array)
                .ok_or_else(|| "Все элементы списка должны быть текстом".into())
        }
    }
}

/// Проверка области: идентификатор не пустой, событие есть в каталоге уведомлений, id DEX по правилу записи (решение 128),
/// id «площадка + тип направления» — «площадка:тип» или «dex_dex» (решение 242).
/// Возвращает Err с причиной, если область неверная.
fn check_scope_id(scope: &Scope) -> Result<(), String> {
    match scope {
        Scope::Global => Ok(()),
        Scope::Venue(id)
        | Scope::Coin(id)
        | Scope::Dex(id)
        | Scope::Channel(id)
        | Scope::VenueDir(id)
            if id.trim().is_empty() =>
        {
            Err("Не указан идентификатор области".into())
        }
        Scope::Event(code) if crate::notify::catalog::find(code).is_none() => {
            Err(format!("События «{code}» нет в каталоге уведомлений"))
        }
        // Решение 128: id DEX может ввести человек — правило записи ключа (settings/scope.rs).
        Scope::Dex(id) => super::scope::check_dex_id(id),
        // Решение 242: id — «площадка:тип» (settings/venue_dir.rs).
        Scope::VenueDir(id) if super::venue_dir::parse_id(id).is_none() => Err(format!(
            "Область «{id}»: нужно «площадка:тип» (тип — cex_dex, dex_cex, cex_cex) или «dex_dex» (одна на все DEX ↔ DEX)"
        )),
        _ => Ok(()),
    }
}

/// Что делает: проверка адреса (решение 121, часть A1). Защищённые https/wss — для любого хоста; открытые http/ws —
/// только для адреса-петли (127.0.0.0/8, ::1, localhost): свой узел BSC на том же сервере слушает
/// http://127.0.0.1:8545 и ws://127.0.0.1:8546, трафик не выходит с сервера, ключ в адресе не утекает.
/// Принимает: адрес строкой. Возвращает: Ok(()) или Err(понятная причина по-русски).
/// Ошибки: неверный адрес; схема не https/wss/http/ws; http/ws для хоста не петли.
pub fn check_url(s: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(s).map_err(|e| format!("Неверный адрес: {e}"))?;
    match url.scheme() {
        "https" | "wss" => Ok(()),
        "http" | "ws" if is_loopback(&url) => Ok(()),
        scheme @ ("http" | "ws") => Err(format!(
            "Схема «{scheme}» разрешена только для адреса на этом же сервере (127.0.0.1, ::1, localhost); \
             для другого хоста нужно защищённое соединение https или wss"
        )),
        other => Err(format!(
            "Схема «{other}» не подходит: нужно https или wss (http или ws — только для 127.0.0.1, ::1, localhost)"
        )),
    }
}

/// Что делает: хост адреса — петля (127.0.0.0/8, ::1 или имя localhost)?
/// Принимает: разобранный адрес. Возвращает: да/нет. Ошибки: нет.
pub fn is_loopback(url: &reqwest::Url) -> bool {
    // host_str даёт IPv6 в квадратных скобках («[::1]») — снимаем их перед разбором IP.
    let Some(host) = url.host_str() else {
        return false;
    };
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    match bare.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => bare.eq_ignore_ascii_case("localhost"),
    }
}

/// Проверка числа по ограничению. Возвращает Err с причиной, если число вне допустимого.
fn check_limit(limit: Limit, n: Decimal) -> Result<(), String> {
    let ok = match limit {
        Limit::None => true,
        Limit::Positive => n > Decimal::ZERO,
        Limit::NonNegative => n >= Decimal::ZERO,
        Limit::Fraction => n >= Decimal::ZERO && n <= Decimal::ONE,
        Limit::Percent => n >= Decimal::ZERO && n <= Decimal::ONE_HUNDRED,
        Limit::PercentOpen => n > Decimal::ZERO && n < Decimal::ONE_HUNDRED,
        Limit::PercentBelow100 => n >= Decimal::ZERO && n < Decimal::ONE_HUNDRED,
    };
    if ok {
        Ok(())
    } else {
        let rule = match limit {
            Limit::None => "любое",
            Limit::Positive => "больше нуля",
            Limit::NonNegative => "ноль или больше",
            Limit::Fraction => "доля от 0 до 1",
            Limit::Percent => "процент от 0 до 100",
            Limit::PercentOpen => "процент больше 0 и меньше 100",
            Limit::PercentBelow100 => "процент от 0 и меньше 100",
        };
        Err(format!("Значение {n} не подходит: нужно {rule}"))
    }
}
