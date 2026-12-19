//! Файл: venues/bsc_dex/check/probe_parallel.rs
//! Что делает: решение 583 (часть H, после 582) — параллельность пробы налогов: P монет одновременно (check.probe_parallel,
//! площадка DEX). Живой факт 8792 19.12: первый проход — 544 монеты × ≈ 15,7 с = 8 524 с, больше tax.max_age_s (7200 с):
//! уже измеренные монеты истекали раньше, чем до них доходила перепроверка (часть B2 держит их свежими, но новые монеты
//! при этом ждут). P монет одновременно делит проход на P.
//! Почему без JoinSet: пробы пачки — одним join в той же задаче цикла налогов, поэтому класс очереди узла Check (task_local
//! gateway/urgency.rs) у всех запросов пробы прежний и ссылки на окружение прохода живут без 'static (у отдельных задач
//! JoinSet класс Check не наследуется). Пул принадлежит одной монете (Entry.coin, pools/registry.rs by_coin): две монеты
//! пачки не пробуют один пул и не пишут факты одного пула. Итоги применяются по очереди в порядке выдачи (tax_pass_apply.rs).
//! Не задана или 1 — по одной монете, как раньше.
//! Кто вызывает: check/tax_pass.rs; тесты.
//! От чего зависит: futures-util (join_all), ctx.rs.
//! Настройки: check.probe_parallel [площадка DEX].

use std::future::Future;

use futures_util::future::join_all;

use super::super::ctx::Ctx;

/// Имя настройки.
pub const NAME: &str = "check.probe_parallel";

/// Сколько монет пробовать одновременно: check.probe_parallel; не задана — 1 (как раньше). Ошибок нет.
pub fn width(ctx: &Ctx) -> usize {
    ctx.int(NAME).map_or(1, |v| v.max(1) as usize)
}

/// Пачка проб: все будущие одним join (в той же задаче), итоги — в порядке пачки. Принимает: пробы. Ошибок нет.
pub async fn run<T, F: Future<Output = T>>(batch: Vec<F>) -> Vec<T> {
    join_all(batch).await
}
