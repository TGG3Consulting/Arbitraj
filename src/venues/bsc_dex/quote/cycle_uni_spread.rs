//! Файл: venues/bsc_dex/quote/cycle_uni_spread.rs
//! Что делает: решение 668 — круги прохода вселенной в своих потоках «arb-uni-circle», dex_dex.runtime_threads штук на время
//! прохода (вынесено из cycle_uni_calc.rs). Места кандидатов и проверок рынка (gateway/cpu_budget.rs) не занимаются, признаки
//! счёта — прохода (cpu.rs carry). Запросы к узлу обслуживает среда прохода.
//!
//! Потоки идут сверх cpu.threads_max, поэтому чистый счёт — с nice 19 (thread_nice.rs): занятым ядрам он уступает. Круг, которому нужно
//! ожидание (light = нет: составная база котирует обмен выручки, книга займа не прочитана), — в потоках с обычным приоритетом, после
//! чистых: внутри него spawn_blocking создаёт потоки общего пула, они получили бы nice 19 и достались бы счёту сделки.
//! Кто вызывает: quote/cycle_uni_calc.rs. От чего зависит: quote/{cycle_uni_calc, cycle_bases, bases_liquid, flash_book, cpu,
//! abandon}.rs, uni_runtime.rs (wanted), thread_nice.rs. Настройки: dex_dex.runtime_threads [вся система].

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::Builder;

use tokio::runtime::Handle;

use super::super::{thread_nice, uni_runtime};
use super::bases_liquid::Via;
use super::cycle_bases::Pass;
use super::cycle_uni_calc::{Job, Out, one};
use super::{abandon, cpu, flash_book};

/// Чистый ли счёт у круга (см. шапку). Ошибок нет.
fn light(p: &Pass<'_>, j: &Job, loan: bool) -> bool {
    let read = |t| !loan || flash_book::known(&p.q.ctx, p.lenders, t, p.block).is_some();
    j.dec.keys().all(|t| p.liquid.via(p.ladder, *t) == Via::Direct && read(*t))
}

/// Круги `fresh` — в своих потоках (см. шапку), итоги — в `todo`. Возвращает: сколько потоков работало сразу; 0 — настройки
/// нет или проход идёт не в потоке счёта (quote/cpu.rs — там ждать можно), посчитает вызывающий. Ошибок нет.
pub(super) fn spread(p: &Pass<'_>, todo: &mut [(Job, Option<Out>)], fresh: &[usize], modes: [bool; 2]) -> usize {
    let (Ok(rt), Some(n)) = (Handle::try_current(), uni_runtime::wanted(&p.q.ctx).filter(|_| abandon::inside())) else {
        return 0;
    };
    let n = usize::try_from(n).unwrap_or(1);
    let (pure, other): (Vec<usize>, Vec<usize>) = fresh.iter().copied().partition(|&i| light(p, &todo[i].0, modes[1]));
    group(p, todo, &pure, modes, (&rt, n, true)).max(group(p, todo, &other, modes, (&rt, n, false)))
}

/// Круги `list` — не больше чем в `n` потоках; `low` — с nice 19. Возвращает: сколько потоков запущено. Ошибок нет.
fn group(p: &Pass<'_>, todo: &mut [(Job, Option<Out>)], list: &[usize], modes: [bool; 2], (rt, n, low): (&Handle, usize, bool)) -> usize {
    let (next, got) = (AtomicUsize::new(0), Mutex::new(Vec::with_capacity(list.len())));
    let (jobs, mut threads) = (&*todo, 0);
    std::thread::scope(|s| {
        for _ in 0..n.min(list.len()) {
            let work = async {
                while let Some(&i) = list.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let out = one(p, &jobs[i].0, modes).await;
                    got.lock().unwrap_or_else(|e| e.into_inner()).push((i, out));
                }
            };
            let (work, rt) = (cpu::carry(Box::pin(work)), rt.clone());
            let run = move || {
                if low {
                    // Не вышло — поток считает с обычным приоритетом, как раньше.
                    let _ = thread_nice::lower();
                }
                rt.block_on(work)
            };
            threads += usize::from(Builder::new().name("arb-uni-circle".into()).spawn_scoped(s, run).is_ok());
        }
    });
    for (i, out) in got.into_inner().unwrap_or_else(|e| e.into_inner()) {
        todo[i].1 = Some(out);
    }
    threads
}
