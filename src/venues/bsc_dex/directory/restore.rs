//! Файл: venues/bsc_dex/directory/restore.rs
//! Что делает: состояние справочника при старте подписки — монеты и встречные токены подписки (prepare), ответы
//! индексатора из SQLite (restore, store.rs: свежие монеты после перезапуска не спрашиваются) и пулы поиска по фабрикам
//! из SQLite (restore_factory, store_factory.rs; ревью 28.11.2026, Б4 — отдельно от индексатора и до проверки его
//! настроек, аудит settle-node п. 2). Вынесено из refresh.rs (ориентир 200 строк). Пересборка подписки не стирает
//! срок и ошибку монеты в памяти (merge, решение 449).
//! Кто вызывает: directory/refresh.rs (restore — первый проход по сети); pools/index.rs begin (prepare, restore,
//! restore_factory — через реэкспорт refresh::*).
//! От чего зависит: ctx.rs, directory/{store,store_factory,mod}.rs.
//! Настройки: нет своих.

use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;

use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::store;

/// Монеты и встречные токены подписки — в состояние справочника (лишние монеты убираются). Ошибок нет.
pub fn prepare(ctx: &Ctx, coins: &HashMap<Address, String>, quotes: HashSet<Address>) {
    ctx.index.with(|s| {
        s.quotes = quotes;
        s.tokens.retain(|a, _| coins.contains_key(a));
        for (a, t) in coins {
            s.tokens.entry(*a).or_default().ticker = t.clone();
        }
    });
}

/// Сохранённое в SQLite — в память (только монеты подписки). Ошибки: Internal.
pub async fn restore(ctx: &Ctx, net: &str, coins: &HashMap<Address, String>) -> GatewayResult<()> {
    let tokens = store::load_tokens(ctx, net).await?;
    let dexes = store::load_dexes(ctx, net).await?;
    ctx.index.with(|s| {
        s.tokens.retain(|a, _| coins.contains_key(a));
        for (a, mut t) in tokens.into_iter().filter(|(a, _)| coins.contains_key(a)) {
            t.ticker = coins[&a].clone();
            if let Some(t) = merge(s.tokens.get(&a), t) {
                s.tokens.insert(a, t);
            }
        }
        if let Some((at, list)) = dexes {
            (s.dexes_at, s.dexes) = (Some(at), list);
        }
    });
    Ok(())
}

/// Решение 449 (TASKS, вопрос «restore стирает срок»): запись SQLite при пересборке подписки не стирает память.
/// Срок последнего запроса (tried_at) и ошибка живут только в памяти — берутся из неё; если память свежее записи
/// (fetched_at позже), запись не нужна (None). После перезапуска памяти нет — запись как прежде.
/// Принимает: монету в памяти (если есть), запись SQLite. Возвращает: что положить в память.
pub fn merge(mem: Option<&super::TokenEntry>, mut stored: super::TokenEntry) -> Option<super::TokenEntry> {
    let Some(old) = mem else {
        return Some(stored);
    };
    if old.fetched_at > stored.fetched_at {
        return None;
    }
    stored.tried_at = old.tried_at;
    stored.error = old.error.clone();
    Some(stored)
}

/// Аудит settle-node п. 2: пулы, найденные фабриками до перезапуска (Б4, store_factory.rs), — в справочник при старте
/// подписки отдельно от индексатора и до проверки его настроек (pools/index.rs begin): не задана хоть одна index.* —
/// пулы фабрик всё равно восстанавливаются и идут на стартовую проверку на узле. Принимает: окружение, монеты подписки.
/// Возвращает: сколько восстановлено (ошибка SQLite — в журнал, 0). Ошибок нет.
pub async fn restore_factory(ctx: &Ctx, coins: &HashMap<Address, String>) -> usize {
    match super::store_factory::restore(ctx, coins).await {
        Ok(0) => 0,
        Ok(n) => {
            let msg = format!(
                "Справочник пулов: из SQLite восстановлено пулов поиска по фабрикам {n} — проверка на узле"
            );
            ctx.log(Level::Info, "dex.index", msg, None).await;
            n
        }
        Err(e) => {
            let msg = format!(
                "Справочник пулов: пулы поиска по фабрикам не восстановлены: {}",
                e.message
            );
            ctx.log(Level::Warn, "dex.index", msg, None).await;
            0
        }
    }
}
