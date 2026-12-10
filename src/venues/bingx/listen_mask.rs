//! Файл: venues/bingx/listen_mask.rs
//! Что делает: решение 497 (spec-T-v9 В.4, Р13.9(5)) — маска ключа потока аккаунта в записи ответа REST пути
//! /openApi/user/auth/userDataStream (user_key.rs). По документации ответ POST — {"listenKey": "…"}
//! (https://bingx-api.github.io/docs-v3/#/en/Spot/Listen%20Key/Generate%20Listen%20Key, как в user_key.rs); поле listenKey на
//! верхнем уровне и в data заменяется на "***". Тело не JSON — пишется целиком заменённым (ключа в памяти здесь нет,
//! подстроку не заменить — безопасная сторона).
//! Кто вызывает: venues/bingx/rest.rs parse.
//! От чего зависит: serde_json.
//! Настройки: нет.

use serde_json::Value;

/// Поле ключа потока в ответе (документация, раздел выше).
const FIELD: &str = "listenKey";

/// Текст ответа с маской ключа. Принимает: тело ответа. Возвращает: JSON с "***" вместо listenKey (верхний уровень и
/// data) или строку-заглушку записи, если тело не JSON. Ошибок нет.
pub fn mask(text: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<Value>(text) else {
        return "<тело не JSON — скрыто: путь ключа потока аккаунта>".to_string();
    };
    hide(&mut v);
    if let Some(d) = v.get_mut("data") {
        hide(d);
    }
    v.to_string()
}

/// Заменяет поле listenKey объекта на "***". Ошибок нет.
fn hide(v: &mut Value) {
    if let Some(k) = v.get_mut(FIELD) {
        *k = Value::String("***".into());
    }
}
