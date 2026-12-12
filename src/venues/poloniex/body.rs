//! Файл: venues/poloniex/body.rs
//! Что делает: строка тела JSON запроса Poloniex (POST, DELETE) — как в официальном SDK: символы вне ASCII записываются
//! последовательностями «\uXXXX» (решение 519). Та же строка уходит в тело запроса и в подпись (rest.rs, sign::payload).
//! Кто вызывает: rest.rs (send).
//! От чего зависит: serde_json.
//! Настройки: нет.
//!
//! Официально: SDK Poloniex github.com/poloniex/polo-sdk-python, polosdk/spot/rest/request.py — тело собирается
//! `body = json.dumps(body)` без аргументов (Python по умолчанию ensure_ascii=True: не-ASCII → «\uXXXX», строчные
//! шестнадцатеричные цифры, символ вне BMP — суррогатной парой), подпись — `requestBody={body}&signTimestamp=…` от той же
//! строки. Документация (https://api-docs.poloniex.com/spot/api/): «POST\DELETE requests should contain application/json
//! type content and be in valid JSON format». Факт сделок 08–09.12.2026: 4 из 4 выводов монет с иероглифами в поле coin
//! (哈基米, 牛逼, 黑马 ×2), отправленных сырыми байтами UTF-8, — отказ 820227 «withdrawal param check error».
//! Тело только из ASCII не меняется ни на байт (запросы монет с латиницей — как раньше).

use serde_json::Value;

/// Что делает: JSON-строка тела с не-ASCII символами в виде «\uXXXX» (как json.dumps SDK с ensure_ascii).
/// Принимает: тело. Возвращает: строку. Ошибок нет.
pub fn to_string(v: &Value) -> String {
    escape_non_ascii(&v.to_string())
}

/// Что делает: заменяет каждый символ вне ASCII на «\uXXXX» (строчные цифры; вне BMP — пара суррогатов). Вне строк JSON
/// у serde_json символов вне ASCII нет, поэтому замена остаётся внутри строковых значений и JSON остаётся тем же.
/// Принимает: JSON-строку. Возвращает: строку только из ASCII. Ошибок нет.
pub fn escape_non_ascii(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 16);
    let mut units = [0u16; 2];
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            for u in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{:04x}", u));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Записанный отказ 08.12.2026 18:13:01: coin=哈基米, network=BSC, amount=3333.66 — та же форма тела, что SDK.
    #[test]
    fn cjk_coin_as_sdk() {
        let v = json!({"coin": "哈基米", "network": "BSC", "amount": "3333.66"});
        let s = to_string(&v);
        assert!(s.is_ascii());
        assert!(s.contains("\"coin\":\"\\u54c8\\u57fa\\u7c73\""));
        assert_eq!(serde_json::from_str::<Value>(&s).unwrap(), v);
    }

    /// Записанный успешный вывод 09.12.2026 00:33:10 (USDT, сеть BSC): тело только из ASCII — байт в байт как раньше.
    #[test]
    fn ascii_body_unchanged() {
        let v = json!({"coin": "USDT", "network": "BSC", "amount": "4.6917332434375"});
        assert_eq!(to_string(&v), v.to_string());
    }

    /// Символ вне BMP — пара суррогатов, как json.dumps Python.
    #[test]
    fn outside_bmp_surrogates() {
        assert_eq!(escape_non_ascii("\"\u{1F600}\""), "\"\\ud83d\\ude00\"");
    }
}
