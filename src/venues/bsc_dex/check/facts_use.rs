//! Файл: venues/bsc_dex/check/facts_use.rs
//! Что делает: решение 583 (часть A; суд Б1–Б6, Н9; владелец 19.12: вариант А) — факты пробы с диска в памяти и в
//! проходе налогов. Включается по площадке: check.facts_max_age_s (площадка DEX, необязательная) — и у Checks
//! рынка, и у Checks вселенной (решение 631: у каждых свой Disk, признак один — Disk::on); не задана — у площадки побайтно как сейчас (И9): нет записи, подъёма, Disk-фактов.
//! - Origin (PoolFacts.origin): Probe{at, block} — ставят и Ok-проба, и откат (Б4, И1); Disk{at, block, expires} — подъём.
//!   Подъём не перетирает Probe (проверка под замком писателя фактов, pool_facts_store.rs).
//! - fresh (select.rs, одна строка) и cycle_grade.rs: Disk-факт после expires — не в котировке и не в отборе (Б3, И3).
//! - probed (check/quoter_favour.rs, Н9): Disk-налоги для «в нашу сторону» — «не измерены».
//! - В проходе (taxes.rs через Disk::skip / Disk::settle): пул с Disk-фактом не пробуется ТОЛЬКО при первой проверке монеты
//!   (Б6); его входы вердикта — ровно те, что дала последняя свежая проба (Б1, И4). Свежий откат или свежий налог выше
//!   наименьшего Disk-налога монеты (перевод — наибольшего) — Disk-факты монеты снимаются, её пулы пробуются в этом же
//!   проходе, вердикт — только по свежим. checked_at монеты = самое старое at взятых Disk-фактов.
//! - Обновление: каждая свежая проба пишет память (Probe) и диск (check/facts_writer.rs); после первого прохода монеты с
//!   Disk-фактами — в «Перепроверить», истёкшие — сразу (tax_cycle.rs, due / disk_coins).
//!
//! Кто вызывает: check/taxes.rs, check/tax_cycle.rs, check/facts_restore.rs, check/facts_writer.rs, quote/select.rs,
//! quote/cycle_grade.rs, check/quoter_favour.rs, check/tax_progress.rs, check/probe_want.rs.
//! От чего зависит: check/state.rs, check/facts_disk.rs.
//! Настройки: check.facts_max_age_s [площадка DEX] — читает tax_cycle.rs раз за шаг и подъём; здесь — только expires.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use alloy_primitives::Address;
use chrono::{DateTime, Utc};

use crate::core::types::PoolRef;

use super::facts_disk::{Fact, Out};
use super::state::{PoolFacts, PoolTaxes};

/// Имя настройки срока Disk-факта.
pub const NAME: &str = "check.facts_max_age_s";

/// Откуда факт пробы пула в памяти.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Origin {
    Probe { at: DateTime<Utc>, block: u64 },
    Disk { at: DateTime<Utc>, block: u64, expires: DateTime<Utc> },
}

/// Disk-факт годен (см. шапку): не Disk или ещё не истёк. Ошибка — причина для select. Ошибок иных нет.
pub fn fresh(f: &PoolFacts) -> Result<(), String> {
    match f.origin {
        Some(Origin::Disk { expires, .. }) if Utc::now() >= expires => {
            Err(format!("факт пробы с диска старше {NAME} — ждёт свежей пробы"))
        }
        _ => Ok(()),
    }
}

/// Налоги пула для правила «в нашу сторону» (Н9): Disk-налоги — как не измеренные. Ошибок нет.
pub fn probed(f: &PoolFacts) -> Option<&PoolTaxes> {
    match f.origin {
        Some(Origin::Disk { .. }) => None,
        _ => f.taxes.as_ref(),
    }
}

/// Входы вердикта монеты по пулам (как в taxes.rs run).
#[derive(Default)]
pub struct Acc {
    pub measured: Vec<PoolTaxes>,
    pub single: Vec<PoolTaxes>,
    pub zero: bool,
    pub misses: Vec<(bool, String)>,
    pub failed: Vec<String>,
    pub unmeasured: Vec<String>,
    /// Помехи узла и окружения, незаданные настройки (имя) — не вердикт.
    pub env: Vec<String>,
    pub config: Vec<(String, Option<String>)>,
    /// Была ли у монеты проба пула (М11 критики: время пробы — только таких монет, check/tax_progress.rs).
    pub probed: bool,
}

impl Acc {
    /// Входы одного итога пробы (ровно как taxes.rs по свежей пробе). Принимает: итог, название DEX. Ошибок нет.
    pub fn add(&mut self, out: &Out, dex: &str) {
        match out {
            Out::Ok { taxes: Some(t), single, miss, .. } => {
                if t.sell_pct.is_none()
                    && let Some(m) = miss
                {
                    self.misses.push(m.clone());
                }
                if *single { self.single.push(t.to_mem()) } else { self.measured.push(t.to_mem()) }
            }
            Out::Ok { taxes: None, .. } => self.zero = true,
            Out::Gone { unmeasured: true, text } => self.unmeasured.push(text.clone()),
            Out::Gone { unmeasured: false, text } => self.failed.push(format!("{dex}: {text}")),
        }
    }

    /// Б1: свежие входы противоречат Disk-фактам монеты — откат или налог выше наименьшего Disk (перевод — наибольшего).
    /// Принимает: Disk-итоги. Ошибок нет.
    pub fn conflicts(&self, disk: &[Arc<Fact>]) -> bool {
        if !self.failed.is_empty() {
            return true;
        }
        let taxes: Vec<PoolTaxes> = disk
            .iter()
            .filter_map(|f| match &f.out {
                Out::Ok { taxes: Some(t), .. } => Some(t.to_mem()),
                _ => None,
            })
            .collect();
        let min_buy = taxes.iter().map(|t| t.buy_pct).min();
        let min_sell = taxes.iter().filter_map(|t| t.sell_pct).min();
        let max_tr = taxes.iter().map(|t| t.transfer_pct).max();
        self.measured.iter().chain(&self.single).any(|t| {
            min_buy.is_some_and(|m| t.buy_pct > m)
                || min_sell.zip(t.sell_pct).is_some_and(|(m, s)| s > m)
                || max_tr.is_some_and(|m| t.transfer_pct > m)
        })
    }
}

/// Факты с диска у одних Checks (рынка или вселенной): поднятые (для входов вердикта), поздние (пула ещё нет в реестре), монеты яруса 0
/// (тождество не совпало или факт истёк), срок, включено ли.
#[derive(Default)]
pub struct Disk {
    pub(super) on: std::sync::atomic::AtomicBool,
    pub(super) max_age_s: std::sync::atomic::AtomicU64,
    pub(super) facts: Mutex<HashMap<PoolRef, Arc<Fact>>>,
    pub(super) late: Mutex<HashMap<PoolRef, Fact>>,
    pub(super) stale: Mutex<HashSet<Address>>,
    /// Газ перевода токенов с диска: (газ, годен до) — check/facts_gas.rs.
    pub(super) gas: Mutex<HashMap<Address, (u64, DateTime<Utc>)>>,
    /// М7 критики: пулы со свежей пробой в этом процессе (итог или откат) — факт с диска на них не ложится; решение 631:
    /// и начало самого нового записанного замера (check/newest.rs).
    pub newest: super::newest::Newest,
    pub writer: super::facts_writer::Map,
}

impl Disk {
    /// Включено ли (check.facts_max_age_s площадки задана, по последнему шагу tax_cycle). Ошибок нет.
    pub fn on(&self) -> bool {
        self.on.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Монета — ярус 0 пробы (тождество не совпало или Disk-факт истёк). Ошибок нет.
    pub fn stale(&self, coin: &Address) -> bool {
        self.stale.lock().unwrap_or_else(|p| p.into_inner()).contains(coin)
    }

    /// М7: была ли у пула свежая проба в этом процессе. Ошибок нет.
    pub fn was_probed(&self, r: &PoolRef) -> bool {
        self.newest.has(r)
    }

    /// Поднятый Disk-факт пула. Ошибок нет.
    pub fn fact(&self, r: &PoolRef) -> Option<Arc<Fact>> {
        self.facts.lock().unwrap_or_else(|p| p.into_inner()).get(r).cloned()
    }

    /// Факт снят (свежая проба или Б1). Ошибок нет.
    pub fn forget(&self, r: &PoolRef) {
        self.facts.lock().unwrap_or_else(|p| p.into_inner()).remove(r);
    }
}

/// Пул с годным Disk-фактом пропускается в пробе (только первая проверка монеты, Б6). Принимает: факты пула, Disk,
/// пул, первая ли проверка монеты. Возвращает: Disk-факт. Ошибок нет.
pub fn skip(f: &PoolFacts, disk: &Disk, r: &PoolRef, first: bool) -> Option<Arc<Fact>> {
    if !first || !disk.on() || fresh(f).is_err() {
        return None;
    }
    matches!(f.origin, Some(Origin::Disk { .. })).then(|| disk.fact(r)).flatten()
}

/// Обход Disk-фактов: монеты всех, истёкшие сейчас (пул и монета), ближайший срок.
pub type Scan = (Vec<Address>, Vec<(PoolRef, Address)>, Option<DateTime<Utc>>);

/// Пулы с Disk-фактами. Принимает: итоги проверок, пул →
/// монета. Ошибок нет.
pub fn scan(
    checks: &super::state::Checks,
    coin_of: impl Fn(&PoolRef) -> Option<Address>,
) -> Scan {
    let (mut all, mut gone, mut next) = (HashSet::new(), Vec::new(), None::<DateTime<Utc>>);
    let now = Utc::now();
    checks.for_each_pool(|r, f| {
        if let Some(Origin::Disk { expires, .. }) = f.origin
            && let Some(c) = coin_of(r)
        {
            all.insert(c);
            if now >= expires {
                gone.push((r.clone(), c));
            } else if next.is_none_or(|n| expires < n) {
                next = Some(expires);
            }
        }
    });
    (all.into_iter().collect(), gone, next)
}
