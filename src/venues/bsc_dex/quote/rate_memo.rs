//! Файл: venues/bsc_dex/quote/rate_memo.rs
//! Что делает: решение арбитра 29.11.2026 (ветка claude/settle-base-feed, пункт C) — память выходов пулов курса
//! «встречный X — расчётная монета» при переводе глубины пула в USD (quote/depth_band.rs band_from_rate, прямой путь).
//! Перевод — тот же, что rate::best_in (решение 73: своп ВСЕЙ суммы через лучший достоверный неспящий пул), но выход
//! каждого пула курса на сумму запоминается у слота книги глубины (pools/depth_book.rs) вместе с поколением пула.
//! На следующем расчёте той же суммы своп повторяется только по пулам, чьё поколение сменилось или которых не было;
//! максимум берётся по тем же значениям — итог ТОЧНО равен расчёту без памяти.
//!
//! Зачем (живой бот base_dex 29.11.2026, dex.graph_build): каждый круг графа 500–680 мс, «пулов оценено ~900 (изменённых
//! 1–15, зависимых по курсу ~900)»: любой пул WETH–USDC меняется каждым блоком Base → ключ курса всех ~900 пулов со
//! встречным WETH сменился → у каждого два перевода через best_in = своп по КАЖДОМУ пулу WETH–USDC. С памятью на круге
//! считается своп только по изменившимся пулам курса (обычно 1–3), остальные — из памяти.
//!
//! Почему точно (условия памяти):
//! • выход pool_quote::swap — функция записи пула и суммы и настроек: состояние, карта тиков, бины, достоверность и
//!   комиссия входят в поколение (pools/state_gen.rs), время блока сделки берётся из настройки интервала блока
//!   (Ctx::next_block — настройка, не часы); остальное в записи пула после чтения не меняется;
//! • поэтому строка памяти действует только при той же сумме и том же поколении настроек (Store::generation растёт на
//!   каждое изменение настроек — dex.v2_fee_pct, dex.block_interval_ms, dex.deli_fee_currency и любые другие);
//! • запись с поколением 0 (вне реестра — load::renewed и проверки) из памяти не берётся;
//! • спящий / недостоверный пул в расчёт не идёт (как best_in); мост через обёртку и Brokerbot — без памяти, как раньше.
//! Кто вызывает: quote/depth_band.rs (band_from_rate), pools/depth_book.rs (хранит память у слота).
//! От чего зависит: quote/pool_quote.rs (swap), quote/rate.rs (no_route — тот же отказ), pools/registry.rs (Entry).
//! Настройки: нет своих (поколение настроек — Store::generation).

use std::sync::Arc;

use alloy_primitives::{Address, U256};

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::pools::registry::Entry;
use super::{pool_quote, rate};

/// Выход одного пула курса на сумму строки: ссылка, поколение пула, выход (None — сумма не принята целиком или расчёт
/// невозможен — в максимум не идёт, как в best_in).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Out {
    pool: PoolRef,
    state_gen: u64,
    out: Option<U256>,
}

/// Выходы пулов курса на одну сумму.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    amount: U256,
    outs: Vec<Out>,
}

/// Память перевода одного пула: поколение настроек и строки сумм (покупка, продажа).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RateMemo {
    settings: u64,
    rows: Vec<Row>,
}

/// Работа одного перевода: прежняя память (из слота), новая (в слот) и сколько свопов посчитано заново (замер).
#[derive(Default)]
pub struct Work {
    pub prev: Option<RateMemo>,
    pub next: RateMemo,
    pub swaps: u64,
}

impl Work {
    /// Работа с памятью слота. Принимает: окружение (поколение настроек), прежнюю память. Ошибок нет.
    pub fn new(ctx: &Ctx, prev: Option<RateMemo>) -> Work {
        let settings = ctx.settings.generation();
        Work {
            prev: prev.filter(|m| m.settings == settings),
            next: RateMemo {
                settings,
                rows: Vec::new(),
            },
            swaps: 0,
        }
    }

    /// Выход прежней памяти: пул той же суммы с тем же поколением (не 0). Ошибок нет.
    fn remembered(&self, amount: U256, e: &Entry, hint: usize) -> Option<Option<U256>> {
        if e.state_gen == 0 {
            return None;
        }
        let row = self
            .prev
            .as_ref()?
            .rows
            .iter()
            .find(|r| r.amount == amount)?;
        let same = |o: &&Out| o.pool == e.pool.reference && o.state_gen == e.state_gen;
        row.outs
            .get(hint)
            .filter(same)
            .or_else(|| row.outs.iter().find(same))
            .map(|o| o.out)
    }

    /// Наибольший выход по пулам курса на точный вход `token_in` (как rate::best_in, с памятью). Принимает: окружение,
    /// пулы «X — расчётная», X (для текста отказа), токен входа, сумму. Ошибки: NoRoute — как у best_in.
    pub fn best(
        &mut self,
        ctx: &Ctx,
        pools: &[Arc<Entry>],
        quote: Address,
        token_in: Address,
        amount: U256,
    ) -> GatewayResult<U256> {
        let mut row = Row {
            amount,
            outs: Vec::with_capacity(pools.len()),
        };
        for (i, e) in pools.iter().filter(|e| e.valid && !e.asleep).enumerate() {
            let out = match self.remembered(amount, e, i) {
                Some(o) => o,
                None => {
                    self.swaps += 1;
                    pool_quote::swap(ctx, e, token_in, true, amount)
                        .ok()
                        .filter(|s| s.complete)
                        .map(|s| s.amount_out)
                }
            };
            row.outs.push(Out {
                pool: e.pool.reference.clone(),
                state_gen: e.state_gen,
                out,
            });
        }
        let best = row.outs.iter().filter_map(|o| o.out).max();
        self.next.rows.push(row);
        best.ok_or_else(|| rate::no_route(ctx, quote))
    }
}
