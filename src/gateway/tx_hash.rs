//! Файл: gateway/tx_hash.rs
//! Что делает: сравнение хешей транзакций из ответов площадок после нормализации (решение 118, Я-16 / А-🟠6):
//! нижний регистр, без префикса «0x», только часть до первого «:».
//! Кто вызывает: адаптеры бирж (venues/bingx/transfers.rs, venues/mexc/transfers.rs) — поиск депозита по хешу;
//! решение 624: venues/mexc/transfers.rs, core/transfers.rs (clean — хеш вывода без хвоста), core/credit_watch.rs (norm);
//! решение 562 (Р14): core/transfer_unread.rs (in_json — есть ли хеш перевода в сыром ответе ошибки),
//! core/deposit_unread_open.rs (norm — ключ учёта переводов паузы).
//! От чего зависит: serde_json (in_json).
//! Настройки: нет.
//!
//! Зачем: формат хеша в истории депозитов биржи в документации не задан. У MEXC в примере deposit/hisrec
//! (https://www.mexc.com/api-docs/spot-v3/wallet-endpoints/deposit-historysupporting-network) txId без «0x», в истории
//! выводов transHash — с «0x»; у других бирж бывает вид «хеш:индекс». Хеш транзакции BSC — 32 байта в hex (регистр
//! hex незначим), поэтому одна и та же транзакция должна находиться при любом из этих видов.

/// Что делает: приводит хеш к виду для сравнения.
/// Принимает: хеш как его отдала площадка или сеть.
/// Возвращает: нижний регистр, без пробелов по краям, без «0x»/«0X», до первого «:».
/// Ошибки: нет.
pub fn norm(h: &str) -> String {
    let h = h.trim();
    let h = h.split(':').next().unwrap_or_default();
    let h = h
        .strip_prefix("0x")
        .or_else(|| h.strip_prefix("0X"))
        .unwrap_or(h);
    h.to_ascii_lowercase()
}

/// Что делает: решение 624 — хеш вывода без хвоста «:N» (живые ответы MEXC 19–23.12.2026: txId «0x8834…9ac9:1»; такой
/// хеш узел не разбирает). Снимается только двоеточие с цифрами в конце, прочие виды хешей — как есть. Принимает: хеш
/// площадки. Возвращает: хеш без хвоста; «» — хеша нет (пусто или слово «null»). Ошибки: нет.
pub fn clean(h: &str) -> String {
    let h = h.trim();
    if h.eq_ignore_ascii_case("null") {
        return String::new();
    }
    match h.rsplit_once(':') {
        Some((tx, n)) if !tx.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => tx.to_string(),
        _ => h.to_string(),
    }
}

/// Что делает: та же ли это транзакция.
/// Принимает: два хеша в любом из видов (с «0x» и без, любой регистр, с суффиксом «:индекс»).
/// Возвращает: true — совпали после нормализации; пустой хеш не совпадает ни с чем.
/// Ошибки: нет.
pub fn same(a: &str, b: &str) -> bool {
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && a == b
}

/// Что делает: решение 562 (Р14) — есть ли в сыром ответе площадки (JSON) строковое значение — тот же хеш (same), на
/// любой глубине. Ищется по значениям, а не подстрокой: кусок числа или короткий идентификатор не совпадёт.
/// Принимает: сырой текст, хеш. Возвращает: true — найдено; текст не JSON или хеш пуст — false. Ошибки: нет.
pub fn in_json(raw: &str, hash: &str) -> bool {
    if norm(hash).is_empty() {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(raw).is_ok_and(|v| has(&v, hash))
}

/// Что делает: обход значения JSON (глубина ограничена разбором serde_json). Принимает: значение, хеш.
/// Возвращает: true — строка с тем же хешем есть. Ошибки: нет.
fn has(v: &serde_json::Value, hash: &str) -> bool {
    match v {
        serde_json::Value::String(s) => same(s, hash),
        serde_json::Value::Array(a) => a.iter().any(|x| has(x, hash)),
        serde_json::Value::Object(m) => m.values().any(|x| has(x, hash)),
        _ => false,
    }
}
