//! Файл: replay/compare.rs
//! Что делает: этап 7, режим compare — два файла прогона (row.rs) → по каждой сети и виду направления: «совпало N /
//! не совпало M / нет входа K» и ID расхождений. БЕЗ сумм: в текст попадают только счётчики, id, сеть, вид
//! направления и категория. Правило: строка есть только в одном файле — расхождение; обе строки no_input — «нет
//! входа»; иначе строки равны целиком — «совпало», нет — «не совпало». Порядок вывода — по ключу (BTreeMap).
//! Кто вызывает: src/bin/cycle_replay.rs, тесты.
//! От чего зависит: replay/row.rs.
//! Настройки: нет.

use std::collections::BTreeMap;

use super::row::{NO_INPUT, Row};

/// Счётчики группы.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Count {
    pub same: u64,
    pub diff: u64,
    pub no_input: u64,
}

/// Итог сравнения.
#[derive(Debug, Default)]
pub struct Cmp {
    /// (сеть, вид направления) → счётчики.
    pub groups: BTreeMap<(String, String), Count>,
    /// ID расхождений с пометкой (сеть, вид, категории до/после).
    pub diffs: Vec<String>,
}

impl Cmp {
    /// Всё совпало (расхождений нет). Ошибок нет.
    pub fn equal(&self) -> bool {
        self.diffs.is_empty()
    }

    /// Что делает: текст итога без сумм. Возвращает: текст. Ошибок нет.
    pub fn text(&self) -> String {
        let mut s = String::new();
        let mut all = Count::default();
        for ((net, dir), c) in &self.groups {
            s.push_str(&format!(
                "{net} {dir}: совпало {} / не совпало {} / нет входа {}\n",
                c.same, c.diff, c.no_input
            ));
            all.same += c.same;
            all.diff += c.diff;
            all.no_input += c.no_input;
        }
        s.push_str(&format!(
            "ВСЕГО: совпало {} / не совпало {} / нет входа {}\n",
            all.same, all.diff, all.no_input
        ));
        for d in &self.diffs {
            s.push_str(&format!("расхождение: {d}\n"));
        }
        s
    }
}

/// Что делает: сравнение двух прогонов (см. шапку). Принимает: строки «до» и «после». Возвращает: Cmp. Ошибок нет.
pub fn compare(a: &[Row], b: &[Row]) -> Cmp {
    let by = |rows: &[Row]| -> BTreeMap<String, Row> {
        rows.iter().map(|r| (r.id.clone(), r.clone())).collect()
    };
    let (a, b) = (by(a), by(b));
    let mut ids: Vec<&String> = a.keys().chain(b.keys()).collect();
    ids.sort();
    ids.dedup();
    let mut out = Cmp::default();
    for id in ids {
        let (x, y) = (a.get(id), b.get(id));
        let head = x
            .or(y)
            .map(|r| (r.net.clone(), r.dir.clone()))
            .unwrap_or_default();
        let c = out.groups.entry(head.clone()).or_default();
        let cat = |r: Option<&Row>| {
            r.map(|r| r.category.clone())
                .unwrap_or_else(|| "нет строки".into())
        };
        match (x, y) {
            (Some(x), Some(y)) if x.category == NO_INPUT && y.category == NO_INPUT => {
                c.no_input += 1
            }
            (Some(x), Some(y)) if x == y => c.same += 1,
            _ => {
                c.diff += 1;
                out.diffs.push(format!(
                    "{id} [{} {}] {} → {}",
                    head.0,
                    head.1,
                    cat(x),
                    cat(y)
                ));
            }
        }
    }
    out
}
