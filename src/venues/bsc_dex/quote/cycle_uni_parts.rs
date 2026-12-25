//! Файл: venues/bsc_dex/quote/cycle_uni_parts.rs
//! Что делает: решение 668 — время каждой части прохода вселенной в его итог: снимок графа, поиск кругов, тикеры, балансы
//! кошельков, допуск кругов, книги займа, расчёт. Кто вызывает: quote/cycle_scan_uni.rs. От чего зависит: serde_json.
//! Настройки: нет.

use std::time::Instant;

use serde_json::{Map, Value};

/// Части по порядку: имя в данных и мс.
pub struct Parts {
    at: Instant,
    list: Vec<(&'static str, u64)>,
}

impl Default for Parts {
    fn default() -> Parts {
        Parts { at: Instant::now(), list: Vec::new() }
    }
}

impl Parts {
    /// Часть `name` закончилась. Ошибок нет.
    pub fn lap(&mut self, name: &'static str) {
        self.list.push((name, self.at.elapsed().as_millis() as u64));
        self.at = Instant::now();
    }

    /// В строку и данные итога; `calc` — кругов взято из памяти и потоков расчёта. Ошибок нет.
    pub fn told(&self, (text, data): &mut (String, Value), (known, threads): (usize, usize)) {
        let list: Vec<String> = self.list.iter().map(|(n, ms)| format!("{n} {ms}")).collect();
        text.push_str(&format!(" Части прохода, мс: {}; кругов из памяти {known}, потоков {threads}.", list.join(", ")));
        if let Some(d) = data.as_object_mut() {
            let mut parts: Map<String, Value> = self.list.iter().map(|(n, ms)| ((*n).to_string(), Value::from(*ms))).collect();
            parts.insert("known".into(), Value::from(known));
            parts.insert("threads".into(), Value::from(threads));
            d.insert("parts".into(), Value::Object(parts));
        }
    }
}
