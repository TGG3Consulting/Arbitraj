//! Файл: report/deal_replay.rs
//! Что делает: шаг 0 плана docs/notes/plan-networks-currency-2026-12-03.md — прогон «до/после» по записанным сделкам.
//! Каждая запись учёта ядра вида «deal» (core_state) читается из КОПИИ базы и прогоняется через ТЕКУЩИЙ код учёта
//! сделки — те же функции, что зовёт бот при загрузке и закрытии (второй модели нет): разбор записи (serde Deal),
//! сеть незакрытого цикла (cycle_plan::restore_chain), итог «если продать за 0» (Deal::result_if), затраты возврата
//! (deal_return_cost: known / in_progress / unknown_parts / apply), выручка в монетах площадок (proceeds_ledger::cash,
//! has_unpriced), курс цикла (cycle_ledger::of_deal), оценка позиции без цены (daily_value::estimate — худший случай).
//! Итог — одна нормализованная строка JSON на сделку (ключи по алфавиту); сравнение двух прогонов — deal_replay_cmp.rs.
//! Живые котировки, стаканы, узел и настройки здесь не участвуют — только то, что записано в сделке.
//! Сеть записи — как у ядра (core/chain.rs): у монеты сделки есть «chain» — она; нет — сеть по умолчанию, её задаёт
//! вызывающий (у живой базы BSC — «bsc», CLAUDE.md «старые записи без сети — это BSC»).
//! Кто вызывает: src/bin/deal_replay.rs; тест tests/deal_replay.rs.
//! От чего зависит: core (deal, cycle_plan, deal_return_cost, proceeds_ledger, cycle_ledger, daily_value, ledger::KIND),
//! storage/ledger_db.rs (open_file_read_only — ровно указанный файл, только чтение), sha2, hex.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::core::deal::Deal;
use crate::storage::ledger_db;

/// Что делает: читает все записи сделок (id, тело JSON) из учёта ядра, по id — РОВНО из указанного файла (любое имя),
/// только на чтение. Раньше база открывалась через Db::open_existing, и учёт брался из ledger.sqlite рядом
/// (ledger_db::path_near) — имя файла игнорировалось; это был дефект.
/// Принимает: путь файла учёта (ledger.sqlite или его копия под другим именем).
/// Возвращает: пары (id, тело). Ошибки: файла нет / не SQLite / нет таблицы core_state.
pub fn read_file(path: &std::path::Path) -> Result<Vec<(String, String)>, String> {
    let c = ledger_db::open_file_read_only(path)?;
    let err = |e: rusqlite::Error| format!("{}: {e}", path.display());
    let mut st = c
        .prepare("SELECT id, body FROM core_state WHERE kind = ?1 ORDER BY id")
        .map_err(err)?;
    let it = st
        .query_map([crate::core::ledger::KIND], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(err)?;
    it.collect::<Result<Vec<_>, _>>().map_err(err)
}

/// Что делает: сеть записи сделки, как у ядра: сеть монеты сделки, без неё — сеть по умолчанию.
/// Принимает: сделку (после restore_chain), сеть по умолчанию. Возвращает: id сети. Ошибок нет.
pub fn net_of(d: &Deal, default_net: &str) -> String {
    match &d.direction.asset.chain {
        Some(c) => c.0.clone(),
        None => default_net.to_string(),
    }
}

/// Что делает: проходит ли сеть фильтр. Принимает: сеть записи, фильтр (None — все сети). Ошибок нет.
pub fn net_pass(net: &str, filter: Option<&str>) -> bool {
    filter.is_none_or(|f| f == net)
}

/// Что делает: sha256 канонического JSON (ключи объектов по алфавиту — serde_json без preserve_order).
/// Принимает: значение. Возвращает: hex. Ошибок нет.
fn digest(v: &Value) -> String {
    hex::encode(Sha256::digest(v.to_string().as_bytes()))
}

/// Что делает: сумма как строка (точное десятичное без float). Ошибок нет.
fn dec(x: Decimal) -> Value {
    Value::String(x.to_string())
}

/// Что делает: прогоняет одну запись через текущий код учёта.
/// Принимает: id и тело записи, сеть по умолчанию, фильтр сети (None — все).
/// Возвращает: None — запись другой сети; Some(строка) — нормализованная строка. Запись не разбирается текущим кодом —
/// строка с полем «error» (сеть «?»; входит в любой фильтр — потеря записи видна при сравнении). Ошибок нет.
pub fn row(id: &str, body: &str, default_net: &str, filter: Option<&str>) -> Option<Value> {
    let stored: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return Some(json!({"id": id, "net": "?", "error": format!("JSON: {e}")})),
    };
    let mut d: Deal = match serde_json::from_value(stored.clone()) {
        Ok(d) => d,
        Err(e) => return Some(json!({"id": id, "net": "?", "error": format!("Deal: {e}")})),
    };
    // Как при загрузке учёта (core/ledger_load.rs): сеть незакрытого цикла — из плана.
    crate::core::cycle_plan::restore_chain(&mut d);
    let net = net_of(&d, default_net);
    if !net_pass(&net, filter) {
        return None;
    }
    Some(figures(id, &net, &stored, d))
}

/// Что делает: всё, что текущий код учёта детерминированно выводит из записи сделки.
/// Принимает: id, сеть, исходное тело, сделку. Возвращает: строку JSON. Ошибок нет.
fn figures(id: &str, net: &str, stored: &Value, d: Deal) -> Value {
    use crate::core::{cycle_ledger, daily_value, deal_return_cost as rc, proceeds_ledger as pl};
    let again = serde_json::to_value(&d).unwrap_or(Value::Null);
    let mut after = d.clone();
    let return_delta = rc::apply(&mut after);
    let est = daily_value::estimate(&d, Err("прогон без цены".into()));
    json!({
        "id": id,
        "net": net,
        "step": serde_json::to_value(d.step).unwrap_or(Value::Null),
        "open": d.is_open(),
        "body_stored_sha256": digest(stored),
        "body_reserialized_sha256": digest(&again),
        "round_trip_same": &again == stored,
        "invested": dec(d.invested),
        "proceeds": dec(d.proceeds),
        "spent": dec(d.spent),
        "qty": dec(d.qty),
        "dust": dec(d.dust),
        "plan_profit_usd": dec(d.plan_profit_usd),
        "result_usd": d.result_usd.map(dec),
        "return_cost_usd": d.return_cost_usd.map(dec),
        "provisional_usd": d.provisional_usd.map(dec),
        "result_if_zero": dec(d.result_if(Decimal::ZERO)),
        "return_known": dec(rc::known(&d)),
        "return_in_progress": rc::in_progress(&d),
        "return_unknown_parts": rc::unknown_parts(&d),
        "return_apply_delta": dec(return_delta),
        "result_after_return": after.result_usd.map(dec),
        "cash": pl::cash(&d).map_or(Value::Null, dec),
        "cash_unpriced": pl::has_unpriced(&d),
        "cycle_rate": dec(cycle_ledger::of_deal(&d)),
        "estimate_no_price": dec(est.amount),
        "estimate_no_price_priced": est.priced,
    })
}
