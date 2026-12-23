//! Файл: tests/ladder_path/prologue.rs
//! Что делает: пролог узла теста (решение 585 ч. 4, книги ончейн) — вызовы условного мейкера, которые публичный узел
//! исполняет ПЕРЕД запросом бота поверх закреплённого блока: книга с заявками вместо пустой. Код протоколов не меняется,
//! заявки ставят их обычные функции, балансы мейкера — подменой слотов; в сеть ничего не уходит.
//! • eth_simulateV1 — вызовы пролога встают в начало первого блока запроса, из ответа их итоги убираются;
//! • eth_call к адресам `seen_by` (рынок, читатель, роутер книги) — тот же вызов через eth_simulateV1 после пролога;
//!   ответ приводится к виду eth_call. Остальные чтения от заявок не зависят и уходят как есть.
//!
//! Запросы бота в записи — без пролога (ключ записи — запрос бота). Паника — вызов мейкера откатился.
//! Кто вызывает: tests/ladder_path/node.rs, tests/ladder_path_books.rs. От чего зависит: serde_json.

use serde_json::{Value, json};

/// Пролог (см. шапку): вызовы мейкера, подмены состояния (адрес → объект подмены), адреса, чьи ответы от него зависят.
#[derive(Default, Clone)]
pub struct Prologue {
    pub calls: Vec<Value>,
    pub state: Vec<(String, Value)>,
    pub seen_by: Vec<String>,
    /// Вызовы мейкера, которые видны только на блоках позже закреплённого (сдвиг цены), — после `calls`.
    pub later: Vec<Value>,
}

impl Prologue {
    /// Запрос с прологом: (метод, параметры). None — запрос от пролога не зависит. Принимает готовые параметры для
    /// публичного узла (блок закреплён, контракты теста подставлены) и закреплённый блок.
    pub fn put(&self, method: &str, params: &Value, pinned: u64) -> Option<(&'static str, Value)> {
        let mut p = match method {
            _ if self.calls.is_empty() => return None,
            "eth_simulateV1" => params.clone(),
            "eth_call" if self.sees(&params[0]) => {
                let over = params.get(2).cloned().unwrap_or_else(|| json!({}));
                json!([{"blockStateCalls": [{"stateOverrides": over, "calls": [params[0]]}], "validation": false}, params[1]])
            }
            _ => return None,
        };
        let block = &mut p[0]["blockStateCalls"][0];
        let own = block["calls"].as_array().expect("вызовы симуляции").clone();
        block["calls"] = json!([self.at(params, pinned), own].concat());
        for (a, over) in &self.state {
            let slot = &mut block["stateOverrides"][a.as_str()];
            assert!(slot.get("state").is_none(), "{a}: полная подмена состояния и пролог вместе");
            for (k, v) in over.as_object().expect("подмена") {
                let Some(diff) = v.as_object() else {
                    slot[k.as_str()] = v.clone();
                    continue;
                };
                for (x, y) in diff {
                    slot[k.as_str()][x.as_str()] = y.clone();
                }
            }
        }
        Some(("eth_simulateV1", p))
    }

    /// Ответ узла на запрос с прологом → ответ на запрос бота `method`. Паника — вызов мейкера откатился.
    pub fn strip(&self, method: &str, params: &Value, pinned: u64, mut got: Value) -> Value {
        if got.get("result").is_none() {
            return got;
        }
        let calls = got["result"][0]["calls"].as_array_mut().expect("итоги симуляции");
        for (i, c) in calls.drain(..self.at(params, pinned).len()).enumerate() {
            assert_eq!(c["status"], "0x1", "вызов мейкера {i} откатился: {c}");
        }
        if method == "eth_simulateV1" {
            return got;
        }
        let c = calls.remove(0);
        if c["status"] == "0x1" {
            return json!({"result": c["returnData"]});
        }
        json!({"error": {"code": 3, "message": "execution reverted", "data": c["returnData"]}})
    }

    /// Вызовы мейкера на блоке запроса: после закреплённого — и `later`. Ошибок нет.
    fn at(&self, params: &Value, pinned: u64) -> Vec<Value> {
        let block = params[1].as_str().and_then(|b| u64::from_str_radix(b.trim_start_matches("0x"), 16).ok());
        let mut calls = self.calls.clone();
        if block.is_some_and(|b| b > pinned) {
            calls.extend(self.later.iter().cloned());
        }
        calls
    }

    /// Зависит ли вызов от заявок: получатель — из seen_by. Ошибок нет.
    fn sees(&self, call: &Value) -> bool {
        let to = call["to"].as_str().unwrap_or_default().to_lowercase();
        self.seen_by.contains(&to)
    }
}
