//! Файл: venues/bsc_dex/pools/rate_held.rs
//! Что делает: решение 640-б — удержанный курс встречных токенов вселенной DEX ↔ DEX. Обмен в пуле «WETH — расчётная» менял ключ глубины
//! у всех пулов со встречным WETH, и граф переоценивал почти всю вселенную. Таблица держит курс, пока он не ушёл больше чем на
//! dex_dex.rate_step_pct:
//! - Record — запись встречного X: поколение, копии пулов курса на момент удержания (лидеры — лучшие хотя бы на одной контрольной сумме —
//!   и остальные), контрольные суммы и выходы на них, с какого момента какой пул недостоверен;
//! - Table — все записи и настройки, на которых они посчитаны; читатель берёт её целиком одним Arc;
//! - ячейка таблицы у книги глубины вселенной — rate_cell.rs. Пишет её только владелец графа (rate_turn.rs), остальные читают.
//!
//! Курс решает только «глубокий или мелкий» и порядок пулов пары: прибыль, газ и границы считаются по живым пулам.
//! Работает целиком или никак (rule): вселенная, заданы шаг и срок, dex.graph_background = да, расчётная монета закреплена контрактом. Иначе — живой курс, как раньше; рынок
//! таблицу не читает никогда.
//! Кто вызывает: pools/{depth_key, depth_book, rate_turn, graph_work_rate, graph_owner, graph_publish, graph_finish, depth_review,
//! universe_sides, universe_load}.rs, quote/{shallow_rate, rate_uni}.rs.
//! От чего зависит: pools/{depth_rate, registry}.rs, ctx.rs. Настройки: dex_dex.rate_step_pct, dex_dex.rate_lost_s, dex.graph_background,
//! dex.min_pool_liquidity_usd, dex.depth_band_pct [площадка DEX].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::tokens_universe::anchor;
use super::depth_rate::Rate;
use super::registry::Entry;

/// Шаг курса, %.
pub const STEP: &str = "dex_dex.rate_step_pct";
/// Сколько секунд недостоверный пул курса участвует в сверке удержанной копией.
pub const LOST: &str = "dex_dex.rate_lost_s";

/// Настройки курса с шагом.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    pub step: Decimal,
    pub lost: Duration,
}

/// Правило, если курс с шагом работает (см. шапку). None — не вселенная или чего-то не задано. Ошибок нет.
pub fn rule(ctx: &Ctx) -> Option<Rule> {
    if !ctx.universe {
        return None;
    }
    let step = ctx.dec(STEP).ok().filter(|s| *s > Decimal::ZERO)?;
    let lost = Duration::from_secs(ctx.int(LOST).ok()?);
    (background(ctx) && anchored(ctx)).then_some(Rule { step, lost })
}

/// Граф вселенной строит фоновый владелец. Ошибок нет.
fn background(ctx: &Ctx) -> bool {
    ctx.flag("dex.graph_background").unwrap_or(false)
}

/// Расчётная монета закреплена контрактом: по ней выбирается встречный (universe_sides.rs). Ошибок нет.
fn anchored(ctx: &Ctx) -> bool {
    anchor(ctx).first().is_some_and(|a| a.contract.is_some())
}

/// Шаг задан, а курс с шагом не работает: чего не хватает (для журнала). Ошибок нет.
pub fn missing(ctx: &Ctx) -> Option<&'static str> {
    if !ctx.universe || !ctx.dec(STEP).is_ok_and(|s| s > Decimal::ZERO) {
        return None;
    }
    let need = [(LOST, ctx.int(LOST).is_ok()), ("dex.graph_background", background(ctx)), ("dex.settlement_contract", anchored(ctx))];
    need.into_iter().find(|n| !n.1).map(|n| n.0)
}

/// Курс с шагом в настройках графа (graph_cache.rs graph_settings): сменился — полная сборка. Не работает — пусто. Ошибок нет.
pub fn stamp(ctx: &Ctx) -> String {
    rule(ctx).map(|r| format!("; курс с шагом {} %, срок {} с", r.step.normalize(), r.lost.as_secs())).unwrap_or_default()
}

/// Настройки и расчётная монета, на которых посчитаны записи: сменились — таблица целиком заново.
#[derive(Debug, Clone, PartialEq)]
pub struct Basis {
    pub usdt: Address,
    pub usdt_dec: u8,
    pub min: Decimal,
    pub band: Decimal,
}

/// Контрольная сумма: входит ли X (иначе — расчётная монета), сколько и какой выход был при удержании.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub sell: bool,
    pub amount: U256,
    pub out: U256,
}

/// Запись встречного X (см. шапку).
#[derive(Clone)]
pub struct Record {
    pub rate: Rate,
    pub points: Vec<Point>,
    /// Пул записи недостоверен, спит или пропал — с какого момента. Срок вышел — отметка остаётся, пока пул не вернулся.
    pub lost: HashMap<PoolRef, Instant>,
    /// Когда запись сверяли: сроки, вышедшие к этому моменту, учтены.
    pub checked: Instant,
}

impl Record {
    /// Поколение записи. Ошибок нет.
    pub fn generation(&self) -> u64 {
        self.rate.marks.first().copied().unwrap_or(0)
    }

    /// Все пулы записи: лидеры, затем остальные. Ошибок нет.
    pub fn pools(&self) -> impl Iterator<Item = &Arc<Entry>> {
        self.rate.pools.iter().chain(self.rate.rest.iter().flat_map(|r| r.iter()))
    }
}

/// Записи по встречному токену.
#[derive(Clone, Default)]
pub struct Table {
    /// None — таблица ещё не наполнялась.
    pub basis: Option<Basis>,
    pub records: HashMap<Address, Record>,
}

impl Table {
    /// Курс X к расчётной монете `usdt`. None — записи нет (тогда — живой курс). Ошибок нет.
    pub fn rate(&self, usdt: Address, x: Address) -> Option<Rate> {
        self.record(usdt, x).map(|r| r.rate.clone())
    }

    /// Запись X. None — нет или расчётная монета другая. Ошибок нет.
    pub fn record(&self, usdt: Address, x: Address) -> Option<&Record> {
        self.records.get(&x).filter(|_| self.basis.as_ref().is_some_and(|b| b.usdt == usdt))
    }

    /// Поколение записи X (0 — записи нет). Ошибок нет.
    pub fn generation(&self, x: &Address) -> u64 {
        self.records.get(x).map_or(0, Record::generation)
    }
}

pub use super::rate_cell::{Held, pinned};
