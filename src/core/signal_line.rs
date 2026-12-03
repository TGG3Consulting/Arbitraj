//! Файл: core/signal_line.rs
//! Что делает: этап 3 полного цикла — строка журнала сигналов и решений (storage/signal_log.rs) из уже посчитанного:
//! чистые функции, без чтения настроек и без пересчёта. Вызываются в потоке записи (core/signal_rec.rs кладёт в
//! очередь замыкание, которое их зовёт), поэтому сериализация расчёта идёт не на пути расчёта.
//! Формат строки (JSON, версия v = 1):
//!   t — время решения (RFC 3339, снято в момент решения); src — «calc» (полный расчёт кандидата), «sieve» (отсев по
//!   границе), «cycle» (цикл DEX ↔ DEX); net — сеть (id) или null и net_err — почему не определена; coin — монета
//!   (тикер, сеть, адрес контракта; у цикла — базовая монета); buy_on, sell_on — площадки; type — вид направления
//!   (cex_dex, dex_cex, cex_cex, dex_dex; null — вид площадки не найден); decision — «accept» (вход) или «reject»;
//!   code — стабильный вид причины для сравнения «до/после» (текст причины без чисел, core/reject_shape.rs; у входа —
//!   «accept»; у отбора циклов — свой код: not_executable, no_net, net_not_positive, other_venue); reason — текст причины
//!   с числами; calc — итог расчёта (Calc без котировок сторон: объём, цены, вложено, выручка, строки затрат, затраты,
//!   прибыль, σ, T, подбор объёма); sieve — данные границы отсева; cycle — сигнал цикла целиком (вход, выход, газ,
//!   чаевые, прибыль, шаги); start — итог входа (запущена / сухой / причина отказа исполнителя); audit — контрольный
//!   расчёт отсева.
//! Кто вызывает: core/signal_rec.rs, тесты (tests/core_signal_log.rs — на записанных отказах).
//! От чего зависит: core/types (Direction, DexCycle), core/reject_shape.rs, serde_json.
//! Настройки: нет.

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::core::types::{DexCycle, Direction};

/// Версия формата строки.
pub const VERSION: u32 = 1;

/// Что известно о решении по направлению (биржа ↔ DEX, биржа ↔ биржа).
pub struct Dir<'a> {
    pub at: DateTime<Utc>,
    pub src: &'static str,
    pub net: Result<String, String>,
    pub d: &'a Direction,
    /// Вид направления (cex_dex …); None — не найден.
    pub kind: Option<String>,
    /// None — вход; Some — отказ с текстом причины.
    pub reason: Option<&'a str>,
    /// Calc как JSON (serde_json::to_value) — котировки сторон и направление из него убираются.
    pub calc: Option<Value>,
    pub sieve: Option<Value>,
    pub start: Option<&'a str>,
    pub audit: bool,
}

/// Что делает: строка решения по направлению. Принимает: Dir. Возвращает: JSON-строку. Ошибок нет.
pub fn dir_line(x: Dir<'_>) -> String {
    let calc = x.calc.map(|mut c| {
        if let Some(m) = c.as_object_mut() {
            for k in ["buy_quote", "sell_quote", "direction"] {
                m.remove(k);
            }
        }
        c
    });
    let (decision, code) = match x.reason {
        None => ("accept", "accept".to_string()),
        Some(r) => ("reject", super::reject_shape::shape(r)),
    };
    let (net, net_err) = split(x.net);
    json!({
        "v": VERSION, "t": x.at, "src": x.src, "net": net, "net_err": net_err,
        "coin": x.d.asset, "buy_on": x.d.buy_on, "sell_on": x.d.sell_on, "type": x.kind,
        "decision": decision, "code": code, "reason": x.reason, "calc": calc, "sieve": x.sieve,
        "start": x.start, "audit": x.audit,
    })
    .to_string()
}

/// Что делает: строка решения по циклу DEX ↔ DEX. Принимает: время, сеть, сигнал цикла, код (None — вход), текст
/// причины, итог входа. Возвращает: JSON-строку. Ошибок нет.
pub fn cycle_line(
    at: DateTime<Utc>,
    net: Result<String, String>,
    c: &DexCycle,
    code: Option<&str>,
    reason: Option<&str>,
    start: Option<&str>,
) -> String {
    let (decision, code) = match (code, reason) {
        (None, None) => ("accept", "accept".to_string()),
        (Some(k), _) => ("reject", k.to_string()),
        (None, Some(r)) => ("reject", super::reject_shape::shape(r)),
    };
    let (net, net_err) = split(net);
    json!({
        "v": VERSION, "t": at, "src": "cycle", "net": net, "net_err": net_err,
        "coin": { "ticker": c.base_ticker, "bsc_contract": c.base },
        "buy_on": c.venue, "sell_on": c.venue, "type": "dex_dex",
        "decision": decision, "code": code, "reason": reason, "cycle": c, "start": start,
    })
    .to_string()
}

/// Сеть или причина, почему не определена.
fn split(net: Result<String, String>) -> (Option<String>, Option<String>) {
    match net {
        Ok(n) => (Some(n), None),
        Err(e) => (None, Some(e)),
    }
}
