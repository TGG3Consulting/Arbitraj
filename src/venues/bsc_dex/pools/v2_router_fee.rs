//! Файл: venues/bsc_dex/pools/v2_router_fee.rs
//! Что делает: решение 560 — «комиссия пары по роутеру»: комиссия простой пары V2 в долях 1e-6, которую сверка с
//! квотером доказала по ответам роутера своей DEX на одном блоке (check/quoter_fee.rs). Здесь: книга найденных
//! комиссий (Book: пул → комиссия и блок доказательства; лежит в реестре, только память — перезапуск = книга пуста),
//! правило «простая пара V2» (plain), источник комиссии DEX (source — одна функция для всех, кто решает «держать
//! найденную комиссию или снять»), «подходит ли пул для доказательства» (allowed), тексты журнала и строка экрана.
//! Книга — единственный источник найденной комиссии; Pool.fee_pips записи реестра — её отражение: пул в книге — у его
//! записи fee_pips = Some(книга). Книга и запись меняются только под замком записи реестра (v2_router_fee_reg.rs);
//! порядок замков всегда «реестр → книга»; одна книга читается и без замка реестра (экран «Монеты»).
//! Не путать с настройкой dex.v2_router_fee_pips (SafeSwap, quote/router_pricing.rs): та — комиссия формулы роутера,
//! которую задаёт человек у особого вида; здесь — комиссия пары, найденная ботом и доказанная на блоке.
//! Кто вызывает: pools/v2_router_fee_reg.rs, pools/registry.rs (поле, retain), pools/index_watch.rs (тексты),
//! pools/depth_facts.rs (detail), check/quoter_fee.rs (allowed, тексты), check/quoter_batch_rules.rs (source); тесты.
//! От чего зависит: registry.rs (Entry, Registry), families.rs, family_variant.rs, depth_book.rs (label),
//! quote/v2_pair_quote.rs (kind_on), quote/virtual_quoter.rs (on), ctx.rs.
//! Настройки: dex.v2_fee_source, dex.quoter_virtual, dex.v2_fee_pct [DEX] (только чтение).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use rust_decimal::Decimal;

use crate::core::types::{PoolKind, PoolRef, PoolState};

use super::super::ctx::Ctx;
use super::super::quote::{v2_pair_quote, virtual_quoter};
use super::depth_book::label;
use super::families::{Family, Proto};
use super::family_variant::Variant;
use super::registry::{Entry, Registry};

/// Найденная комиссия пары: доли 1e-6 и блок, на котором она доказана.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub pips: u32,
    pub block: u64,
}

/// Книга найденных комиссий. Дешёво клонируется (общая карта); пусто — одно атомарное чтение без замка.
#[derive(Clone, Default)]
pub struct Book {
    map: Arc<Mutex<HashMap<PoolRef, Found>>>,
    /// Сколько пулов в книге (меняется под замком карты).
    len: Arc<AtomicUsize>,
}

impl Book {
    /// Короткий замок карты (берётся так же, как замок реестра: отравленный — всё равно читается). Ошибок нет.
    fn lock(&self) -> MutexGuard<'_, HashMap<PoolRef, Found>> {
        self.map.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Пуста ли книга — одно атомарное чтение, без замка. Ошибок нет.
    fn empty(&self) -> bool {
        self.len.load(Ordering::Acquire) == 0
    }

    /// Найденная комиссия пула. None — пула в книге нет (книга пуста — без замка). Ошибок нет.
    pub fn get(&self, r: &PoolRef) -> Option<Found> {
        if self.empty() {
            return None;
        }
        self.lock().get(r).copied()
    }

    /// Записывает комиссию пула. Зовётся только под замком записи реестра (v2_router_fee_reg.rs). Ошибок нет.
    pub(super) fn put(&self, r: &PoolRef, f: Found) {
        let mut m = self.lock();
        m.insert(r.clone(), f);
        self.len.store(m.len(), Ordering::Release);
    }

    /// Забывает пул. Зовётся только под замком записи реестра. Возвращает: что было. Ошибок нет.
    pub(super) fn remove(&self, r: &PoolRef) -> Option<Found> {
        if self.empty() {
            return None;
        }
        let mut m = self.lock();
        let was = m.remove(r);
        self.len.store(m.len(), Ordering::Release);
        was
    }

    /// Забывает пулы, снятые из реестра (registry.rs retain — под замком записи реестра). Ошибок нет.
    pub(super) fn forget(&self, gone: &[PoolRef]) {
        if gone.is_empty() || self.empty() {
            return;
        }
        let mut m = self.lock();
        for r in gone {
            m.remove(r);
        }
        self.len.store(m.len(), Ordering::Release);
    }
}

/// Простая пара V2 (без настроек): протокол и вид V2, вариант исходника Base, состояние — два резерва, свой контракт
/// пары, крючков нет, у вида есть свой роутер (не v2_fork_executor). Ровно у таких пар расчёт — формула math/v2.rs
/// с комиссией Pool.fee_pips или dex.v2_fee_pct. Принимает: запись. Ошибок нет.
pub fn plain(e: &Entry) -> bool {
    let f = e.family;
    f.proto == Proto::V2
        && e.pool.kind == PoolKind::V2
        && f.variant == Variant::Base
        && matches!(e.pool.state, PoolState::V2 { .. })
        && matches!(e.pool.reference, PoolRef::Contract(_))
        && e.pool.hooks.is_none()
        && !v2_pair_quote::kind_on(f)
}

/// Источник комиссии пар DEX по настройке dex.v2_fee_source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Прочитана и равна fixed: одна комиссия на всю DEX (dex.v2_fee_pct).
    Fixed,
    /// Прочитана и не fixed (pool, factory, pool_retained): комиссию пары читает код пары или фабрики.
    Own,
    /// Не прочитана: не задана или ошибка чтения.
    Unknown,
}

/// Источник комиссии DEX. Принимает: окружение, вид пула. Возвращает: Source. Ошибок нет (не читается — Unknown).
pub fn source(ctx: &Ctx, f: &Family) -> Source {
    match ctx.dex_text("dex.v2_fee_source", f.id) {
        Ok(v) if v == "fixed" => Source::Fixed,
        Ok(_) => Source::Own,
        Err(_) => Source::Unknown,
    }
}

/// Подходит ли пул для доказательства комиссии по роутеру: простая пара V2, квотер DEX — роутер (тот же отбор, что в
/// quote/quoter.rs out_at: не виртуальный квотер) и источник комиссии DEX — fixed. Принимает: окружение, запись.
/// Ошибок нет.
pub fn allowed(ctx: &Ctx, e: &Entry) -> bool {
    plain(e)
        && !virtual_quoter::on(ctx, e.family.id, e.family.proto)
        && source(ctx, e.family) == Source::Fixed
}

/// Доли 1e-6 → проценты без хвостовых нулей. Ошибок нет.
fn pct(pips: u32) -> Decimal {
    (Decimal::from(pips) / Decimal::from(10_000u32)).normalize()
}

/// Начало строки журнала о пуле: «DEX тикер (пул)». Ошибок нет.
pub fn title(e: &Entry) -> String {
    format!(
        "{} {} ({})",
        e.family.title,
        e.ticker,
        label(&e.pool.reference)
    )
}

/// Текст журнала «комиссия найдена или сменилась» (Info, dex.pool). Принимает: запись, прежнюю найденную комиссию
/// (None — была общая DEX), новую, число входов доказательства (покупка, продажа), `own` — пара пускает только свой
/// роутер (решение 625). Ошибок нет.
pub fn found_text(e: &Entry, was: Option<u32>, f: Found, inputs: (usize, usize), own: bool) -> String {
    let how = if own { "обмен через свой роутер" } else { "прямой обмен" };
    let was = match was {
        Some(p) => p.to_string(),
        None => "общая DEX (dex.v2_fee_pct)".to_string(),
    };
    format!(
        "{}: комиссия пары {was} → {} из 1e6 — по ответу роутера, доказана на блоке {} (входов: покупка {}, продажа \
         {}; пара приняла {how} в обе стороны) (решение 560)",
        title(e),
        f.pips,
        f.block,
        inputs.0,
        inputs.1
    )
}

/// Текст журнала «найденная комиссия снята» (Info, dex.pool). Принимает: запись, снятую комиссию. Ошибок нет.
pub fn dropped_text(e: &Entry, was: u32) -> String {
    format!(
        "{}: комиссия пары по роутеру {was} из 1e6 снята — источник комиссии DEX больше не fixed (решение 560)",
        title(e)
    )
}

/// Строка подробностей пула для экрана «Монеты» (pools/depth_facts.rs): найденная комиссия, блок доказательства и
/// общая комиссия DEX рядом. Принимает: окружение, реестр, запись. Возвращает: None — пула в книге нет. Ошибок нет.
pub fn detail(ctx: &Ctx, reg: &Registry, e: &Entry) -> Option<String> {
    let f = reg.router_fee(&e.pool.reference)?;
    let common = match ctx.dex_dec("dex.v2_fee_pct", e.family.id) {
        Ok(v) => format!("{} %", v.normalize()),
        Err(_) => "не задана".to_string(),
    };
    Some(format!(
        "комиссия пары по роутеру: {} % (доказана на блоке {}); общая у DEX dex.v2_fee_pct — {common}",
        pct(f.pips),
        f.block
    ))
}
