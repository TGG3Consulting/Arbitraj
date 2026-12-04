//! Файл: replay/raw_out.rs
//! Что делает: запись результата прогона — JSON lines (одна строка — одно событие, ключи по алфавиту — serde_json без
//! preserve_order) и постоянный список входов фильтра и сигнала биржа ↔ биржа, которых в журнале бирж нет
//! (строки {"k":"no_input"} в начале файла; место в коде — файл:строка ветки claude/decisions-1203, 47c71afae).
//! Кто вызывает: replay/raw_run.rs, replay/raw_eval.rs.
//! От чего зависит: serde_json.
//! Настройки: нет.

use std::collections::BTreeMap;
use std::io::Write;

use serde_json::{Value, json};

/// Входы, которых нет в журнале бирж: (что, где в коде бота).
pub const NO_INPUT: &[(&str, &str)] = &[
    (
        "налог перевода монеты (замер проверки налогов DEX): монета считается без замера",
        "core/rebuild_blacklist.rs:42-47, core/transfer_tax.rs:50",
    ),
    (
        "проверки налогов DEX (блок чёрного списка по налогам): монета считается без блока",
        "core/rebuild_blacklist.rs:57-65, core/blacklist.rs:86",
    ),
    (
        "пара ответа ставки комиссии (путь REST без параметров): ставка известна, только если все ответы одинаковы",
        "venues/bingx/fees.rs:169-176, venues/mexc/fees.rs:118-124",
    ),
    (
        "подтверждение тихой пары по REST-стакану (путь без символа)",
        "venues/bingx/book.rs:121-160, venues/bingx/book_print.rs",
    ),
    (
        "стакан из ответа REST сторожа (t79, путь без символа)",
        "venues/bingx/book_rest.rs, core/feed_rest_book.rs",
    ),
    (
        "снимок /api/v3/depth для стакана изменений MEXC (путь без символа)",
        "venues/mexc/fast_book.rs, venues/mexc/fast_snap.rs:74-107",
    ),
    (
        "обрыв соединения (стаканы объявляются недостоверными, MarketEvent::Invalidated)",
        "venues/bingx/ws.rs, core/market_state.rs:166-177",
    ),
    (
        "справочник одной монеты vs весь (один путь config/getall): ответы сливаются по тикеру",
        "venues/bingx/wallet.rs:46-63",
    ),
    (
        "нативная монета и обёртка (решение 62) и сети, кроме сети по умолчанию",
        "core/net_chain.rs:66-103, core/registry_native.rs",
    ),
    (
        "моменты пересчёта ядра (signal.eval_min_interval_ms, очередь тиков): пересчёт на каждом кадре стакана",
        "core/tick.rs, core/evaluate.rs:32",
    ),
];

/// Писатель результата.
pub struct Out {
    w: Box<dyn Write>,
    /// Пометки «нет входа» по ходу прогона: текст → число.
    pub seen: BTreeMap<String, u64>,
}

impl Out {
    /// Что делает: писатель поверх потока; сразу пишет постоянный список «нет входа». Ошибки: запись.
    pub fn new(w: Box<dyn Write>) -> Result<Self, String> {
        let mut o = Out {
            w,
            seen: BTreeMap::new(),
        };
        for (what, at) in NO_INPUT {
            o.line(json!({ "k": "no_input", "what": what, "where": at }))?;
        }
        Ok(o)
    }

    /// Что делает: одна строка JSON. Ошибки: запись.
    pub fn line(&mut self, v: Value) -> Result<(), String> {
        writeln!(self.w, "{v}").map_err(|e| e.to_string())
    }

    /// Что делает: учитывает пометку «нет входа» по ходу прогона. Ошибок нет.
    pub fn note(&mut self, text: String) {
        *self.seen.entry(text).or_default() += 1;
    }

    /// Что делает: итог — пометки и сводка; сброс потока. Ошибки: запись.
    pub fn finish(mut self, summary: Value) -> Result<(), String> {
        let seen = std::mem::take(&mut self.seen);
        for (what, n) in seen {
            self.line(json!({ "k": "no_input_seen", "what": what, "count": n }))?;
        }
        self.line(summary)?;
        self.w.flush().map_err(|e| e.to_string())
    }
}
