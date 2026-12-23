//! Файл: tests/route_common/stage2.rs
//! Что делает: решение 579, этап 3 (nocex/design.md Р7, §6; Т8-регресс dexdex_before_*) — сигналы DEX ↔ DEX по
//! вселенной после этапа 3 не беднее этапа 2: каждая строка «вселенная» записи этапа 2
//! (tests/data/nocex_579_stage3/dexdex_before_stage2.txt — вывод tests/dexdex_signals_before_after.rs на коде
//! d5c8b930a, CI 50495634485) есть и сейчас — тот же круг, та же база; чистая прибыль в USD не ниже (до 4 знаков, как
//! в записи). Записи с прибылью None — круг и база должны остаться.
//! Кто вызывает: tests/dexdex_signals_before_after.rs (compare). От чего зависит: rust_decimal.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::str::FromStr;

use rust_decimal::Decimal;

/// Что делает: проверка (см. шапку) таблицы «круг → база → USD» `a` по метке записи `tag`. Ошибок нет (паника — тест).
pub fn check(tag: &str, a: &BTreeMap<String, BTreeMap<String, Option<Decimal>>>) {
    let rec = std::fs::read_to_string("tests/data/nocex_579_stage3/dexdex_before_stage2.txt").expect("запись этапа 2");
    let pre = format!("dexdex_before_after: {tag} | ");
    let mut n = 0;
    for l in rec.lines().filter_map(|l| l.strip_prefix(pre.as_str())) {
        let f: Vec<&str> = l.split(" | ").collect();
        let (c, uni) = (f[0], f[2].trim_start_matches("вселенная: "));
        for part in uni.split(", ").filter(|x| *x != "-") {
            let (base, rest) = part.split_once(' ').expect("база и прибыль");
            let was = rest.strip_prefix("Some(").and_then(|x| x.split(')').next()).map(|x| Decimal::from_str(x).expect("число"));
            let now = a.get(c).and_then(|m| m.get(base)).unwrap_or_else(|| panic!("{tag}: пропал сигнал этапа 2: {c} база {base}"));
            if let Some(w) = was {
                assert!(now.is_some_and(|x| x.round_dp(4) >= w), "{tag}: {c} база {base}: USD {now:?} ниже этапа 2 ({w})");
            }
            n += 1;
        }
    }
    assert!(n > 0, "{tag}: в записи этапа 2 нет сигналов вселенной — сравнивать нечего");
}
