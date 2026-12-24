//! Файл: venues/bsc_dex/quote/size_memory/tally.rs
//! Что делает: решение 642 — счёт памяти котировок подбора и запись раз в минуту по площадке (журнал dex.size_memory):
//! сколько котировок подбора прошло через память, сколько попаданий, запомнено, не запомнено из-за смены входов за время
//! счёта, расхождений; среднее время попадания (hit_us_mean: отпечаток до котировки, перед счётом и поиск), добавка промаха
//! (miss_extra_us_mean: отпечаток после счёта и запись, у check — и сверка) и сам счёт (calc_us_mean); готовый итог «окупается» (pays). Расхождение (только режим check) пишет монету,
//! сторону и имена разошедшихся полей — без сумм и цен.
//! Кто вызывает: quote/size_memory/{memo, entry}.rs.
//! От чего зависит: ctx.rs (log), book.rs (size).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::storage::journal::Level;
use crate::venues::bsc_dex::ctx::Ctx;

use super::book;

/// Как часто пишется сводка (задание 642: раз в минуту).
const EVERY: Duration = Duration::from_secs(60);

/// Итог одной котировки подбора.
#[derive(Default)]
pub struct Note {
    pub hit: bool,
    pub kept: bool,
    pub moved: bool,
    pub wrong: Option<String>,
    /// Цена попадания: два отпечатка и поиск.
    pub look: Duration,
    /// Цена промаха сверх неё: отпечаток после счёта, сверка с памятью (check), запись.
    pub keep: Duration,
    /// Время счёта; None — ответ взят из памяти.
    pub calc: Option<Duration>,
}

struct Sum {
    since: Instant,
    asked: u64,
    hits: u64,
    kept: u64,
    moved: u64,
    wrong: u64,
    example: Option<String>,
    look: Duration,
    keep: Duration,
    calc: Duration,
    calcs: u64,
}

impl Sum {
    fn new() -> Sum {
        Sum {
            since: Instant::now(),
            asked: 0,
            hits: 0,
            kept: 0,
            moved: 0,
            wrong: 0,
            example: None,
            look: Duration::ZERO,
            keep: Duration::ZERO,
            calc: Duration::ZERO,
            calcs: 0,
        }
    }
}

static SUMS: LazyLock<Mutex<HashMap<&'static str, Sum>>> = LazyLock::new(Default::default);

/// Что делает: учесть котировку; прошла минута — сводка в журнал отдельной задачей (котировка записи не ждёт).
/// Принимает: окружение, итог. Ошибок нет.
pub fn note(ctx: &Ctx, n: Note) {
    let done = {
        let mut all = SUMS.lock().unwrap_or_else(|p| p.into_inner());
        let s = all.entry(ctx.place.id).or_insert_with(Sum::new);
        s.asked += 1;
        s.hits += u64::from(n.hit);
        s.kept += u64::from(n.kept);
        s.moved += u64::from(n.moved);
        s.wrong += u64::from(n.wrong.is_some());
        s.example = s.example.take().or(n.wrong);
        s.look += n.look;
        s.keep += n.keep;
        s.calc += n.calc.unwrap_or_default();
        s.calcs += u64::from(n.calc.is_some());
        (s.since.elapsed() >= EVERY).then(|| std::mem::replace(s, Sum::new()))
    };
    if let Some(s) = done {
        let ctx = ctx.clone();
        tokio::spawn(async move { report(&ctx, s).await });
    }
}

/// Среднее, мкс. Ошибок нет.
fn mean(sum: Duration, n: u64) -> u128 {
    sum.as_micros() / u128::from(n.max(1))
}

/// Окупается ли память (docs/FIRST_RUN.md): доля × счёт > попадание + (1 − доля) × добавка промаха, доля = hits / asked —
/// здесь то же, умноженное на asked. None — счёта за минуту не было, сравнивать не с чем. Ошибок нет.
fn pays(s: &Sum) -> Option<bool> {
    let miss = u128::from(s.asked - s.hits) * mean(s.keep, s.calcs);
    let cost = u128::from(s.asked) * mean(s.look, s.asked) + miss;
    (s.calcs > 0).then(|| u128::from(s.hits) * mean(s.calc, s.calcs) > cost)
}

async fn report(ctx: &Ctx, s: Sum) {
    let (sets, points) = book::size(ctx.place.id);
    let level = if s.wrong > 0 {
        Level::Warn
    } else {
        Level::Info
    };
    let pays = pays(&s);
    let word = pays.map_or("нет данных", |p| if p { "да" } else { "нет" });
    let text = format!(
        "память котировок подбора: котировок {}, попаданий {}, расхождений {}, окупается: {word}",
        s.asked, s.hits, s.wrong
    );
    let data = json!({
        "seconds": s.since.elapsed().as_secs(),
        "asked": s.asked,
        "hits": s.hits,
        "kept": s.kept,
        "inputs_moved": s.moved,
        "wrong": s.wrong,
        "wrong_example": s.example,
        "hit_us_mean": mean(s.look, s.asked),
        "miss_extra_us_mean": mean(s.keep, s.calcs),
        "calc_us_mean": mean(s.calc, s.calcs),
        "calcs": s.calcs,
        "pays": pays,
        "sets": sets,
        "points": points,
    });
    ctx.log(level, "dex.size_memory", text, Some(data)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 100 котировок: счёт 5000 мкс, попадание 200, добавка промаха 100.
    fn sum(hits: u64, calcs: u64) -> Option<bool> {
        let us = |n: u64, each: u64| Duration::from_micros(n * each);
        pays(&Sum {
            asked: 100,
            hits,
            calcs,
            look: us(100, 200),
            keep: us(calcs, 100),
            calc: us(calcs, 5000),
            ..Sum::new()
        })
    }

    /// Граница по формуле — доля 300 / 5100 ≈ 5,9 %; в check счёт идёт и при попадании.
    #[test]
    fn verdict_follows_the_share_of_hits() {
        assert_eq!(sum(5, 95), Some(false));
        assert_eq!(sum(6, 94), Some(true));
        assert_eq!(sum(6, 100), Some(true));
        assert_eq!(sum(100, 0), None);
    }
}
