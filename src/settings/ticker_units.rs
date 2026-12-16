//! Файл: settings/ticker_units.rs
//! Что делает: решение 561 — разбор и проверка значения настройки venue.ticker_units (область «площадка»): список строк
//! «ТИКЕР=ЧИСЛО», где ТИКЕР — тикер монеты на этой бирже, ЧИСЛО — сколько токенов контракта в одной единице этого
//! тикера (1000FLOKI=1000). Единица ядра — per_raw = биржевых единиц на токен = 1/ЧИСЛО (как у Binance, denomination);
//! 1/ЧИСЛО должно быть точной десятичной дробью (иначе три единицы не дадут целый токен — unit_ratio.rs).
//! Число из имени тикера не выводится никогда (решение 561, Р2): только то, что вписал владелец.
//! Кто вызывает: settings/value.rs (проверка при записи), core/ticker_units.rs (чтение ядром).
//! От чего зависит: rust_decimal, serde_json.
//! Настройки: venue.ticker_units (разбор значения), своих нет.

use std::collections::HashMap;
use std::str::FromStr;

use rust_decimal::Decimal;
use serde_json::Value;

/// Имя настройки (каталог — settings/catalog/trade.rs).
pub const NAME: &str = "venue.ticker_units";

/// Что делает: разбирает одну строку «ТИКЕР=ЧИСЛО». Принимает: строку. Возвращает: (тикер в верхнем регистре,
/// per_raw = 1/ЧИСЛО). Ошибки: нет «=», пустой тикер, ЧИСЛО не число или ≤ 0, 1/ЧИСЛО — не точная десятичная.
pub fn parse_line(line: &str) -> Result<(String, Decimal), String> {
    let (ticker, number) = line
        .split_once('=')
        .ok_or_else(|| format!("«{line}»: нужно ТИКЕР=ЧИСЛО, например 1000FLOKI=1000"))?;
    let ticker = ticker.trim().to_uppercase();
    if ticker.is_empty() {
        return Err(format!("«{line}»: пустой тикер"));
    }
    let text = number.trim();
    let n = Decimal::from_str(text).map_err(|_| format!("«{line}»: «{text}» — не число"))?;
    if n <= Decimal::ZERO {
        return Err(format!("«{line}»: число токенов в единице тикера должно быть больше нуля"));
    }
    let per_raw = Decimal::ONE
        .checked_div(n)
        .filter(|p| p.checked_mul(n) == Some(Decimal::ONE))
        .ok_or_else(|| {
            format!("«{line}»: 1/{text} — не точная десятичная дробь, такую единицу применить нельзя")
        })?;
    Ok((ticker, per_raw.normalize()))
}

/// Что делает: разбирает всё значение (список строк). Принимает: JSON-значение настройки. Возвращает: тикер → per_raw.
/// Ошибки: не список, элемент не текст, ошибка строки (parse_line), тикер повторён.
pub fn parse(value: &Value) -> Result<HashMap<String, Decimal>, String> {
    let arr = value.as_array().ok_or("Ожидается список строк ТИКЕР=ЧИСЛО")?;
    let mut out = HashMap::new();
    for item in arr {
        let line = item.as_str().ok_or("Все элементы списка должны быть текстом")?;
        if line.trim().is_empty() {
            continue;
        }
        let (ticker, per_raw) = parse_line(line)?;
        if out.insert(ticker.clone(), per_raw).is_some() {
            return Err(format!("Тикер {ticker} указан дважды"));
        }
    }
    Ok(out)
}

/// Что делает: проверка значения при записи (settings/value.rs). Принимает: значение из интерфейса. Возвращает:
/// значение в форме хранения — строки «ТИКЕР=ЧИСЛО» (тикер в верхнем регистре, число без лишних нулей). Ошибки — как у
/// parse.
pub fn validate(value: &Value) -> Result<Value, String> {
    parse(value)?;
    let mut lines = Vec::new();
    for item in value.as_array().into_iter().flatten() {
        let Some(line) = item.as_str().filter(|l| !l.trim().is_empty()) else {
            continue;
        };
        let (ticker, number) = line.split_once('=').unwrap_or((line, ""));
        let n = Decimal::from_str(number.trim()).map_err(|e| e.to_string())?;
        lines.push(Value::String(format!(
            "{}={}",
            ticker.trim().to_uppercase(),
            n.normalize()
        )));
    }
    Ok(Value::Array(lines))
}
