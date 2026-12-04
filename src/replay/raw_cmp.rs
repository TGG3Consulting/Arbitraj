//! Файл: replay/raw_cmp.rs
//! Что делает: сравнение двух результатов прогона сырого журнала («до» и «после» двух сборок): строки сопоставляются
//! по ключу — «filter»: (t, монета), «signal»: (t, направление), «no_input»/«no_input_seen»: текст, «summary»: одна.
//! Итог — «совпало N / не совпало M» и ключи расхождений (вид, момент, ID) без сумм и цен.
//! Кто вызывает: bin/raw_replay.rs (режим compare), tests/raw_replay.rs.
//! От чего зависит: serde_json.
//! Настройки: нет.

use std::collections::BTreeMap;

use serde_json::Value;

/// Итог сравнения.
pub struct Diff {
    pub same: usize,
    /// Ключи расхождений: «вид t ID» и где строка (обе / только до / только после).
    pub differ: Vec<String>,
}

impl Diff {
    /// Что делает: текст итога (не больше `limit` ключей). Ошибок нет.
    pub fn text(&self, limit: usize) -> String {
        let mut s = format!("совпало {} / не совпало {}\n", self.same, self.differ.len());
        for k in self.differ.iter().take(limit) {
            s.push_str(k);
            s.push('\n');
        }
        if self.differ.len() > limit {
            s.push_str(&format!("… ещё {}\n", self.differ.len() - limit));
        }
        s
    }
}

/// Что делает: ключ строки результата. Принимает: строку JSON. Возвращает: ключ. Ошибки: не JSON.
fn key(v: &Value) -> String {
    let g = |n: &str| v.get(n).map(|x| x.to_string()).unwrap_or_default();
    match v.get("k").and_then(Value::as_str).unwrap_or_default() {
        "filter" => format!("filter {} {}", g("t"), g("coin")),
        "signal" => format!("signal {} {}", g("t"), g("id")),
        "summary" => "summary".into(),
        k => format!("{k} {}", g("what")),
    }
}

/// Что делает: строки файла по ключу (повтор ключа — номер повтора в ключе). Ошибки: строка не JSON.
fn index(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut m = BTreeMap::new();
    for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.is_empty()) {
        let v: Value = serde_json::from_str(l).map_err(|e| format!("строка {}: {e}", i + 1))?;
        let mut k = key(&v);
        let mut n = 1;
        while m.contains_key(&k) {
            n += 1;
            k = format!("{} #{n}", key(&v));
        }
        m.insert(k, l.to_string());
    }
    Ok(m)
}

/// Что делает: сравнивает два результата. Принимает: тексты «до» и «после». Возвращает: Diff. Ошибки: формат.
pub fn compare(before: &str, after: &str) -> Result<Diff, String> {
    let (a, b) = (index(before)?, index(after)?);
    let mut d = Diff {
        same: 0,
        differ: vec![],
    };
    for (k, la) in &a {
        match b.get(k) {
            Some(lb) if lb == la => d.same += 1,
            Some(_) => d.differ.push(format!("{k}: разные")),
            None => d.differ.push(format!("{k}: только до")),
        }
    }
    for k in b.keys().filter(|k| !a.contains_key(*k)) {
        d.differ.push(format!("{k}: только после"));
    }
    Ok(d)
}
