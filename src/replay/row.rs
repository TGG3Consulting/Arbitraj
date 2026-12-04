//! Файл: replay/row.rs
//! Что делает: этап 7 — нормализованная строка прогона по одному моменту и запись файла прогона. Строка: id момента,
//! сеть, вид направления, монета, площадки, время момента (из записи), категория (exact — точно / approx —
//! приблизительно / no_input — нет входа), пометка (что приблизительно или чего нет), итог пересчёта текущим кодом
//! (объём, затраты по строкам, прибыль, проходит ли пороги, или причина отказа подбора) и записанный итог (для
//! сверки). Детерминированность: строки сортируются по id, числа — нормализованным текстом, полей времени прогона нет.
//! Кто вызывает: replay/run.rs, replay/compare.rs, src/bin/cycle_replay.rs.
//! От чего зависит: serde, core/costs_types.rs (Calc).
//! Настройки: нет.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::costs_types::Calc;

/// Категории строки.
pub const EXACT: &str = "exact";
pub const APPROX: &str = "approx";
pub const NO_INPUT: &str = "no_input";

/// Строка затрат.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub kind: String,
    pub stage: String,
    pub amount: String,
    pub asset: String,
    pub usdt: Option<String>,
}

/// Итог пересчёта текущим кодом.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Res {
    pub qty: String,
    pub sell_qty: String,
    pub invested: String,
    pub proceeds: String,
    pub costs: Vec<Line>,
    pub costs_usdt: String,
    pub profit_usd: String,
    pub profit_pct: String,
    /// Проходит пороги прибыли момента (card_max::passes) — решение «вход».
    pub passes: bool,
}

/// Строка прогона.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub net: String,
    /// cex_dex / dex_cex / cex_cex / dex_dex; «?» — вид сторон не установлен.
    pub dir: String,
    pub coin: String,
    pub buy_on: String,
    pub sell_on: String,
    pub t: String,
    pub category: String,
    pub note: Option<String>,
    /// Итог пересчёта (None — нет входа или подбор отказал, тогда fail).
    pub result: Option<Res>,
    pub fail: Option<String>,
    /// Записанный итог (эпизод): объём и прибыль.
    pub rec_qty: Option<String>,
    pub rec_profit: Option<String>,
}

/// Число текстом без хвостовых нулей. Ошибок нет.
pub fn num(x: Decimal) -> String {
    x.normalize().to_string()
}

/// Что делает: итог из расчёта ядра. Принимает: Calc, проходит ли пороги. Возвращает: Res. Ошибок нет.
pub fn res(c: &Calc, passes: bool) -> Res {
    Res {
        qty: num(c.qty),
        sell_qty: num(c.sell_qty),
        invested: num(c.invested),
        proceeds: num(c.proceeds),
        costs: c
            .costs
            .iter()
            .map(|l| Line {
                kind: format!("{:?}", l.kind),
                stage: l.stage.to_string(),
                amount: num(l.amount),
                asset: l.asset.clone(),
                usdt: l.usdt.map(num),
            })
            .collect(),
        costs_usdt: num(c.costs_usdt),
        profit_usd: num(c.profit_usd),
        profit_pct: num(c.profit_pct),
        passes,
    }
}

/// Что делает: текст файла прогона — строки по id, по одной JSON на строку. Принимает: строки. Возвращает: текст.
/// Ошибок нет (сериализация своих типов не падает; упавшая строка пропускается).
pub fn text(mut rows: Vec<Row>) -> String {
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    let mut s = String::new();
    for r in &rows {
        if let Ok(j) = serde_json::to_string(r) {
            s.push_str(&j);
            s.push('\n');
        }
    }
    s
}

/// Что делает: строки из текста файла прогона. Принимает: текст. Возвращает: строки. Ошибки: текст — строка не
/// читается (номер строки).
pub fn parse(text: &str) -> Result<Vec<Row>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| serde_json::from_str(l).map_err(|e| format!("строка {}: {e}", i + 1)))
        .collect()
}
