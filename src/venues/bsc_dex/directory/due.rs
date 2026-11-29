//! Файл: venues/bsc_dex/directory/due.rs
//! Что делает: сроки обновления справочника индексатора: через сколько подойдёт ближайшая монета или список DEX
//! (у монеты с ошибкой — свой срок, index.error_retry_s) и какие ошибки останавливают весь проход.
//! settle-base-discovery п. 1: исчерпан ли счёт вызовов поставщика (calls_spent) — тогда проход останавливается; список
//! DEX после неудачи — через срок повтора ошибки (next_due), а не через index.refresh_s.
//! Кто вызывает: directory/refresh.rs, directory/fetch.rs.
//! От чего зависит: directory/mod.rs (TokenEntry, Snap), directory/gt_parse.rs (calls_limit), ctx.rs.
//! Настройки: нет своих (сроки приходят от refresh.rs).

use std::time::Duration;

use chrono::Utc;

use crate::gateway::errors::{ErrorCode, GatewayError};

use super::super::ctx::Ctx;

/// Ошибка, при которой проход не продолжается (настройка, секреты): остальные монеты дадут то же. Ошибок нет.
pub fn stops(e: &GatewayError) -> bool {
    matches!(e.code, ErrorCode::NotConfigured | ErrorCode::SecretsLocked)
}

/// Исчерпан ли счёт вызовов поставщика: RateLimited, а в сыром ответе — «You've reached N calls limit» (gt_parse::calls_limit).
/// Отказ по частоте (429 без этого текста) — false: его ведёт правило шлюза (limit.rs), проход продолжается.
/// Почему проход останавливается: «Each successful request (HTTP 200) deducts 1 credit from your monthly quota» —
/// https://docs.coingecko.com/demo/reference/authentication ; при исчерпанном счёте любой следующий запрос получит тот
/// же отказ, а по https://docs.coingecko.com/docs/errors-and-rate-limits все ответы (и 4xx) идут в лимит в минуту.
/// Ошибок нет.
pub fn calls_spent(e: &GatewayError) -> bool {
    e.code == ErrorCode::RateLimited && e.raw.as_deref().is_some_and(super::gt_parse::calls_limit)
}

/// Хвост записи журнала об остановке прохода из-за исчерпанного счёта. Принимает: срок повтора, сколько монет прохода
/// не спрошено (None — проход остановлен на списке DEX). Ошибок нет.
pub fn spent_tail(retry: chrono::Duration, left: Option<usize>) -> String {
    let left = left.map_or(String::new(), |n| format!(", не спрошено монет {n}"));
    format!(
        " — счёт вызовов индексатора исчерпан: проход остановлен{left}, повтор через {} с (index.error_retry_s); \
         пулы монет — прежние из SQLite и поиска по фабрикам (index.factory_scan)",
        retry.num_seconds()
    )
}

/// Срок из chrono в std (отрицательный — ноль). Ошибок нет.
pub fn to_wait(d: chrono::Duration) -> Duration {
    d.to_std().unwrap_or(Duration::ZERO)
}

/// Через сколько подойдёт срок ближайшей монеты или списка DEX (не меньше нуля). Принимает: срок обновления, срок
/// повтора после ошибки (у списка DEX — после неудачи, Snap.dexes_failed), срок монеты. Ошибок нет.
pub fn next_due(
    ctx: &Ctx,
    every: chrono::Duration,
    err_every: chrono::Duration,
    gap: &dyn Fn(&super::TokenEntry) -> chrono::Duration,
) -> Duration {
    let now = Utc::now();
    let soonest = ctx.index.with(|s| {
        s.tokens
            .values()
            .map(|t| t.tried_at.or(t.fetched_at).map_or(now, |at| at + gap(t)))
            .chain(std::iter::once({
                let dex_gap = if s.dexes_failed { err_every } else { every };
                s.dexes_tried.or(s.dexes_at).map_or(now, |at| at + dex_gap)
            }))
            .min()
    });
    soonest
        .and_then(|t| (t - now).to_std().ok())
        .unwrap_or(Duration::ZERO)
}
