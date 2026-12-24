//! Файл: core/size_ready.rs
//! Что делает: решение 602 (И5 критики) — действует ли size.bound_mode = search для кандидата. Верх, который ошибся бы,
//! отнимает сделку или даёт неверное «доказано», поэтому включение проверяет КОД, а не владелец: для каждой пары «тип
//! направления · вид пула» набора нужно не меньше size.bound_min_tight ТЕСНЫХ сверок рабочего объёма (верх − расчёт ≤ g,
//! вид — по его маршруту) и ни одного нарушения; усиленному отсеву — ещё сверка живого отсева (lack_sieve). Иначе режим ведёт себя как record, а причина — на экране: в
//! тексте отказа кандидата или цикла и в сводке dex.quote_count (поле size_bound, ключи «… off»).
//! Счётчики — с запуска: после перезапуска search действует, когда сверки накоплены снова.
//! Кто вызывает: core/{sieve_more, sieve_trim, size_topup, size_check, cycle_topup, quote_count_log}.rs, тесты.
//! От чего зависит: core/{size_mode, size_bound_rec}.rs.
//! Настройки: size.bound_mode, size.bound_min_tight (через size_mode.rs).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::settings::store::Store;

use super::size_bound_rec as rec;
use super::size_mode::{Mode, NEED, Rule, rule};

/// Что делает: почему search не действует (см. шапку). Принимает: режим, тип направления, виды пулов набора.
/// Возвращает: None — действует. Ошибок нет.
pub fn lack(r: &Rule, way: &str, kinds: &[&'static str]) -> Option<String> {
    lack_in(&rec::snapshot(), r.need, way, kinds)
}

/// То же по данным счётчикам (тесты). Ошибок нет.
pub fn lack_in(
    counts: &BTreeMap<String, u64>,
    need: Option<u32>,
    way: &str,
    kinds: &[&str],
) -> Option<String> {
    let Some(need) = need else {
        return Some(format!("search не действует: не задана {NEED}"));
    };
    if kinds.is_empty() {
        return Some("search не действует: виды пулов неизвестны".into());
    }
    let of = |k: &str, name: &str| counts.get(&format!("{way} {k} {name}")).copied();
    for k in kinds {
        let bad = of(k, "violation").unwrap_or_default();
        if bad > 0 {
            return Some(format!(
                "search не действует ({way} · {k}): верх ошибся, нарушений {bad} — до перезапуска"
            ));
        }
        let n = of(k, "tight").unwrap_or_default();
        if n < u64::from(need) {
            return Some(format!(
                "search не действует ({way} · {k}): тесных сверок {n} из {need} ({NEED})"
            ));
        }
    }
    None
}

/// Что делает: почему усиленный отсев не действует: как lack, а ещё нужна хоть одна сверка ЖИВОГО отсева (size_live.rs,
/// счётчик live_checked) на каждый вид пула — он берёт курс и газ своим путём (И11). Принимает: как lack. Ошибок нет.
pub fn lack_sieve(r: &Rule, way: &str, kinds: &[&'static str]) -> Option<String> {
    lack_sieve_in(&rec::snapshot(), r.need, way, kinds)
}

/// То же по данным счётчикам (тесты). Ошибок нет.
pub fn lack_sieve_in(
    counts: &BTreeMap<String, u64>,
    need: Option<u32>,
    way: &str,
    kinds: &[&str],
) -> Option<String> {
    let live = |k: &&&str| {
        let n = counts.get(&format!("{way} {k} live_checked"));
        n.is_none_or(|n| *n == 0)
    };
    lack_in(counts, need, way, kinds).or_else(|| {
        let k = kinds.iter().find(live)?;
        Some(format!(
            "усиленный отсев не действует ({way} · {k}): живой отсев ни разу не сверен (live_checked 0)"
        ))
    })
}

/// Что делает: решение 632 — почему отсев без пустых пулов не действует: как lack_sieve, а ещё на каждый вид пула нужна
/// живая сверка верха, который исключение изменило (счётчик live_empty): live_checked её не доказывает. Принимает: как
/// lack. Ошибок нет.
pub fn lack_empty(r: &Rule, way: &str, kinds: &[&'static str]) -> Option<String> {
    lack_empty_in(&rec::snapshot(), r.need, way, kinds)
}

/// То же по данным счётчикам (тесты). Ошибок нет.
pub fn lack_empty_in(
    counts: &BTreeMap<String, u64>,
    need: Option<u32>,
    way: &str,
    kinds: &[&str],
) -> Option<String> {
    let name = rec::LIVE_EMPTY;
    lack_sieve_in(counts, need, way, kinds).or_else(|| {
        let k = kinds.iter().find(|k| {
            let n = counts.get(&format!("{way} {k} {name}"));
            n.is_none_or(|n| *n == 0)
        })?;
        Some(format!(
            "отсев без пустых пулов не действует ({way} · {k}): живой отсев с ними исключёнными ни разу не сверен \
             ({name} 0)"
        ))
    })
}

/// Что делает: счётчики верха для сводки и, при режиме search, причина по каждой паре, где он не действует. Принимает:
/// настройки. Возвращает: None — счётчиков нет. Ошибок нет.
pub fn report(s: &Store) -> Option<Value> {
    let counts = rec::snapshot();
    if counts.is_empty() {
        return None;
    }
    let mut out = json!(counts);
    let Some(r) = rule(s).filter(|r| r.mode == Mode::Search) else {
        return Some(out);
    };
    let pairs: BTreeSet<(&str, &str)> = counts
        .keys()
        .filter_map(|k| {
            let mut w = k.split(' ');
            let (way, kind) = (w.next()?, w.next()?);
            (rec::WAYS.contains(&way) && w.next().is_some()).then_some((way, kind))
        })
        .collect();
    for (way, kind) in pairs {
        if let Some(why) = lack_in(&counts, r.need, way, &[kind]) {
            out[format!("{way} {kind} off")] = json!(why);
        } else if way != rec::WAYS[3]
            && let Some(why) = lack_sieve_in(&counts, r.need, way, &[kind])
        {
            out[format!("{way} {kind} sieve off")] = json!(why);
        } else if [rec::WAYS[0], rec::WAYS[1]].contains(&way)
            && let Some(why) = lack_empty_in(&counts, r.need, way, &[kind])
        {
            out[format!("{way} {kind} empty off")] = json!(why);
        }
    }
    if !super::size_mode::sieve_on(s) {
        out["sieve_more off"] =
            json!("усиленный отсев не действует: sieve.audit_share не больше 0");
    }
    Some(out)
}
