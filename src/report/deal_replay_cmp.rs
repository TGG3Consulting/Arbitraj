//! Файл: report/deal_replay_cmp.rs
//! Что делает: шаг 0 плана сетей — сравнение двух прогонов deal_replay (файлы JSON lines, по строке на сделку).
//! Строки сравниваются целиком (канонический JSON) по id сделки. Итог — только числа строк и ID сделок с расхождением:
//! суммы прибыли в вывод не попадают (вывод идёт в логи CI и в переписку).
//! Кто вызывает: src/bin/deal_replay.rs (режим compare); тест tests/deal_replay.rs.
//! От чего зависит: serde_json.
//! Настройки: нет.

use std::collections::BTreeMap;

/// Итог сравнения: без сумм, только счёт и ID.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Diff {
    /// Строк с одинаковым id и одинаковым содержимым.
    pub same: usize,
    /// ID, у которых содержимое разное.
    pub changed: Vec<String>,
    /// ID только в первом файле («до»).
    pub only_before: Vec<String>,
    /// ID только во втором файле («после»).
    pub only_after: Vec<String>,
}

impl Diff {
    /// Что делает: всё совпало. Ошибок нет.
    pub fn equal(&self) -> bool {
        self.changed.is_empty() && self.only_before.is_empty() && self.only_after.is_empty()
    }

    /// Что делает: текст итога без сумм: «совпало N / не совпало M строк» и ID. Ошибок нет.
    pub fn text(&self) -> String {
        let mut out = format!(
            "совпало {} / не совпало {} строк (только до: {}, только после: {})\n",
            self.same,
            self.changed.len() + self.only_before.len() + self.only_after.len(),
            self.only_before.len(),
            self.only_after.len()
        );
        for (label, ids) in [
            ("расхождение", &self.changed),
            ("только до", &self.only_before),
            ("только после", &self.only_after),
        ] {
            for id in ids {
                out.push_str(&format!("{label}: {id}\n"));
            }
        }
        out
    }
}

/// Что делает: строки файла прогона по id; строка заново приводится к каноническому JSON.
/// Принимает: содержимое файла. Возвращает: id → строка. Ошибки: строка не JSON, нет id, id повторяется
/// (номер строки — без её содержимого).
pub fn index(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (n, line) in text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let v: serde_json::Value =
            serde_json::from_str(line).map_err(|_| format!("строка {}: не JSON", n + 1))?;
        let id = v["id"]
            .as_str()
            .ok_or_else(|| format!("строка {}: нет id", n + 1))?
            .to_string();
        if out.insert(id.clone(), v.to_string()).is_some() {
            return Err(format!("строка {}: id {id} повторяется", n + 1));
        }
    }
    Ok(out)
}

/// Что делает: сравнивает два прогона. Принимает: содержимое файлов «до» и «после».
/// Возвращает: итог. Ошибки: как у index.
pub fn compare(before: &str, after: &str) -> Result<Diff, String> {
    let (a, b) = (index(before)?, index(after)?);
    let mut d = Diff::default();
    for (id, line) in &a {
        match b.get(id) {
            Some(other) if other == line => d.same += 1,
            Some(_) => d.changed.push(id.clone()),
            None => d.only_before.push(id.clone()),
        }
    }
    d.only_after = b
        .keys()
        .filter(|id| !a.contains_key(*id))
        .cloned()
        .collect();
    Ok(d)
}
