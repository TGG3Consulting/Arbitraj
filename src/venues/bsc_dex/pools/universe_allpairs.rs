//! Файл: venues/bsc_dex/pools/universe_allpairs.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §4, таблица pg 4; суд по critique-impl3 Б1, В1, М3, М7) — виды
//! «вопрос по паре» (gap, universe_asks.rs) спрашивают ВСЕ пары монет компоненты, а не только «монета × хаб»:
//! - монеты компоненты — касса (place_cash.rs) и хабы волны 0 ПЕРВЫМИ, затем прочие токены вселенной (order): блоки
//!   «кусок i × кусок j» (j ≥ i) кусками dex_dex.universe_batch идут по i, поэтому пары с кассой и хабами — первыми;
//! - за один проход волн — не больше dex_dex.pairs_blocks_per_pass блоков (blocks): число пар растёт как квадрат числа
//!   монет, без бюджета волна 3 держала бы хвост событий создания и конец прохода часами (Б1; с бюджетом хвост ждёт не
//!   дольше «бюджет × время блока» на вид gap, предел настройки 30 — П3-М1); остаток — со следующего
//!   прохода, место — uni_last (вид, «pairs»); круг пройден — место 0. Новая монета сдвигает номера блоков — блок может
//!   пройти дважды или дождаться следующего круга (М7: круг — сумма проходов при бюджете, не дни ожидания хвоста);
//! - найденное блока — сразу в SQLite и в канал найденного (предотбор и подключение); строка пары без хаба —
//!   источник SRC_PAIRS («впервые подключён этапом 3» — гейт глубины, quote/depth_gate.rs), но только если ключа ещё
//!   нет в uni_pool (fresh, В1): известный пул сохраняет свою запись и источник — гейт на прежние круги не ложится;
//! - ход (монет компоненты, место, всего блоков) — в состояние службы (UniStatus.pairs, экран вселенной, М3).
//!
//! dex_dex.pairs_blocks_per_pass не задана — прохода всех пар нет (виды gap спрашивают «монета × хаб», как до этапа 3).
//! Кто вызывает: pools/universe_more.rs.
//! От чего зависит: pools/{universe_asks (ask, rows, woo_of), universe_store}.rs, storage/universe_db.rs, ctx.rs.
//! Настройки: dex_dex.pairs_blocks_per_pass, dex_dex.universe_batch, dex.multicall3 [площадка DEX].

use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;
use tokio::sync::mpsc;

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::universe_db;

use super::super::ctx::Ctx;
use super::families::Family;
use super::universe_asks::{ask, rows, woo_of};
use super::universe_store::{self as store, POOL, UniPool};

/// Источник строки «пара без хаба, найденная проходом всех пар» (метка этапа 3).
pub const SRC_PAIRS: &str = "pairs";

/// Что делает: порядок монет (см. шапку): `first` (касса, хабы) первыми, затем прочие; без повторов, каждая часть —
/// по адресу. Ошибок нет.
pub fn order(coins: &[Address], first: &[Address]) -> Vec<Address> {
    let mut head: Vec<Address> = first.iter().copied().collect::<HashSet<_>>().into_iter().collect();
    head.sort();
    let mut tail: Vec<Address> = coins.iter().copied().filter(|c| !head.contains(c)).collect::<HashSet<_>>().into_iter().collect();
    tail.sort();
    head.extend(tail);
    head
}

/// Что делает: блоки этого прохода (см. шапку). Принимает: число кусков, место (сделано блоков круга), бюджет.
/// Возвращает: (блоки (i, j), следующее место — 0, если круг пройден, всего блоков круга). Ошибок нет.
pub fn blocks(parts: usize, from: u64, budget: u64) -> (Vec<(usize, usize)>, u64, u64) {
    let total = (parts as u64) * (parts as u64 + 1) / 2;
    let from = if from >= total { 0 } else { from };
    let mut out = Vec::new();
    let mut k = 0u64;
    'all: for i in 0..parts {
        for j in i..parts {
            if out.len() as u64 >= budget {
                break 'all;
            }
            if k >= from {
                out.push((i, j));
            }
            k += 1;
        }
    }
    let next = from + out.len() as u64;
    (out, if next >= total { 0 } else { next }, total)
}

/// Что делает: В1 — строки, чей ключ уже есть в uni_pool, заменяются сохранённой записью (источник прежний); новые —
/// как есть. Ошибки: Internal — база.
pub async fn fresh(ctx: &Ctx, found: Vec<UniPool>) -> GatewayResult<Vec<UniPool>> {
    let keys: Vec<String> = found.iter().map(|r| r.key()).collect();
    let db = universe_db::of(ctx.journal.db()).map_err(|e| ctx.err(ErrorCode::Internal, format!("universe.sqlite: {e}")))?;
    let have: HashMap<String, UniPool> = db
        .load_many(ctx.place.id, POOL, keys)
        .await
        .map_err(|e| ctx.err(ErrorCode::Internal, format!("universe.sqlite (пулы): {e}")))?
        .into_iter()
        .filter_map(|(k, b)| Some((k, serde_json::from_str(&b).ok()?)))
        .collect();
    Ok(found.into_iter().map(|r| have.get(&r.key()).cloned().unwrap_or(r)).collect())
}

/// Что делает: проход всех пар вида `f` в пределах бюджета (см. шапку). Принимает: окружение служб, (Multicall3, пачка),
/// (вид, монеты в порядке order, хабы), бюджет блоков, блок, канал найденного. Возвращает: (строк найдено, место после
/// прохода, всего блоков круга). Ошибки: узел, база, настройки плана.
pub async fn pass(
    ctx: &Ctx,
    (mc, batch): (Address, usize),
    (f, coins, hubs): (&'static Family, &[Address], &[Address]),
    (budget, block): (u64, u64),
    out: &mpsc::Sender<Vec<UniPool>>,
) -> GatewayResult<(usize, u64, u64)> {
    let woo = woo_of(ctx, f).await?;
    let parts: Vec<&[Address]> = coins.chunks(batch.max(1)).collect();
    let from = store::last(ctx, f.id, SRC_PAIRS).await?.unwrap_or(0);
    let (todo, next, total) = blocks(parts.len(), from, budget);
    let start = if from >= total { 0 } else { from };
    let mut n = 0usize;
    for (k, (i, j)) in todo.into_iter().enumerate() {
        let found = ask(ctx, (mc, batch), f, (parts[i], parts[j]), &woo).await?;
        let mut r = rows(&found, block);
        r.iter_mut().filter(|x| !hubs.contains(&x.token0) && !hubs.contains(&x.token1)).for_each(|x| x.source = SRC_PAIRS.into());
        let r = fresh(ctx, r).await?;
        if !r.is_empty() {
            n += r.len();
            store::save_pools(ctx, &r).await?;
            let _ = out.send(r).await;
        }
        let at = start + k as u64 + 1;
        store::set_last(ctx, f.id, SRC_PAIRS, if at >= total { 0 } else { at }).await?;
    }
    store::set_last(ctx, f.id, SRC_PAIRS, next).await?;
    Ok((n, next, total))
}

/// Что делает: ход прохода всех пар вида в состоянии службы (экран вселенной): (вид, монет компоненты, место, всего
/// блоков круга). Ошибок нет.
pub fn note(s: &mut super::super::parts_universe::UniStatus, id: &str, coins: usize, (at, total): (u64, u64)) {
    s.pairs.retain(|x| x.0 != id);
    s.pairs.push((id.to_string(), coins, at, total));
}
