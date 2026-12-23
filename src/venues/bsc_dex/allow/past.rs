//! Файл: venues/bsc_dex/allow/past.rs
//! Что делает: решение 586 (доделка) — прежние исполнители кошельков площадки DEX и адреса прежних значений настроек.
//! Каждая смена исполнителя (развёртывание, запись вручную, снятие, удаление кошелька) уже хранится: таблица
//! dex_wallet_history, «было» и «стало» (settings/accounts/{edit, chain_exec}.rs — виды wallet.executor и wallet.remove),
//! до решения 132 — история настройки exec.executor_address. Берутся адреса ВСЕХ кошельков площадки: кошелёк могли
//! удалить и завести заново под другим id; чужой исполнитель в список не попадёт — остаток разрешения у него 0.
//! Кто вызывает: allow/{spenders, pairs, revoke}.rs. От чего зависит: settings (история, кошельки).
//! Настройки: читает историю exec.executor_address (удалена решением 132), текущих нет.

use alloy_primitives::Address;
use serde_json::Value;

use super::super::ctx::Ctx;

/// Настройка исполнителя до решения 132 (в каталоге её больше нет, история и значение в базе остались).
const LEGACY: &str = "exec.executor_address";

/// Прежний исполнитель: адрес и день последней записи о нём (ГГГГ-ММ-ДД).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Past {
    pub addr: Address,
    pub day: String,
}

/// Все адреса внутри значения настройки или истории (строка, список, объект): слова «0x» и 40 шестнадцатеричных знаков;
/// хеши (64 знака) не подходят. Ошибок нет.
pub fn addresses(v: &Value) -> Vec<Address> {
    match v {
        Value::String(s) => s
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| w.len() == 42 && w.starts_with("0x"))
            .filter_map(|w| w.parse().ok())
            .filter(|a: &Address| !a.is_zero())
            .collect(),
        Value::Array(a) => a.iter().flat_map(addresses).collect(),
        Value::Object(o) => o.values().flat_map(addresses).collect(),
        _ => Vec::new(),
    }
}

/// Исполнители из истории кошельков (Accounts::history, новые первыми), записанные на площадке `venue`: цель «id» —
/// домашняя площадка кошелька, «id@площадка» — другая сеть. Ошибок нет.
pub fn executors(history: &[Value], venue: &str) -> Vec<Past> {
    let mut out: Vec<Past> = Vec::new();
    for h in history {
        let old = match h["what"].as_str() {
            Some("wallet.executor") => [&h["old"], &h["new"]],
            Some("wallet.remove") => [&h["old"]["executor"], &h["new"]],
            _ => continue,
        };
        let target = h["target"].as_str().unwrap_or_default();
        if target.split_once('@').is_some_and(|(_, v)| v != venue) {
            continue;
        }
        add(&mut out, &old, h["at"].as_str());
    }
    out
}

fn add(out: &mut Vec<Past>, values: &[&Value], at: Option<&str>) {
    for addr in values.iter().flat_map(|v| addresses(v)) {
        if !out.iter().any(|p| p.addr == addr) {
            out.push(Past { addr, day: at.unwrap_or_default().chars().take(10).collect() });
        }
    }
}

/// Все исполнители, когда-либо записанные на площадке окружения (включая текущих). Ошибки: база — текстом.
pub async fn of(ctx: &Ctx) -> Result<Vec<Past>, String> {
    let s = &ctx.settings;
    let wallets = s.accounts().history(u32::MAX).await.map_err(|e| format!("история кошельков не прочитана: {e}"))?;
    let mut out = executors(&wallets, ctx.place.id);
    let legacy = s.history(Some(LEGACY.into()), u32::MAX).await.map_err(|e| format!("история настроек не прочитана: {e}"))?;
    for h in &legacy {
        add(&mut out, &[&h["old"], &h["new"]], h["at"].as_str());
    }
    Ok(out)
}
