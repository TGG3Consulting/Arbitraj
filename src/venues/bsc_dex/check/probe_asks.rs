//! Файл: venues/bsc_dex/check/probe_asks.rs
//! Что делает: решение 583 (М12) — заявки «перепроверить сейчас» (кнопка, откат продажи выхода) в порядке идущего прохода
//! налогов (check/probe_order.rs Order), и ярус 0 по сроку (вынесено из probe_order.rs без изменений: raise, raise_due).
//! - ask: монета заявки — раньше всех остальных; заявок несколько — между собой обычным ключом (ярус, время замера, адрес).
//!   Не посещённая монета снимается со своего места (одна проба и на проход, и на заявку), посещённая — пробуется снова;
//!   монеты не из прохода добавляются. Та же монета ещё ждёт по заявке — заявки сливаются. По сроку она в этом проходе уже
//!   не повторяется (замер свежий);
//! - проход конечен: первая заявка монеты в проходе идёт сразу (таких не больше, чем монет), ПОВТОРНАЯ (монета в этом
//!   проходе уже пробовалась по заявке) — не раньше одной обычной монеты после прошлой повторной; когда обычных не
//!   осталось, новые заявки не берутся (check/tax_asks.rs) — их сразу берёт цикл между проходами.
//!
//! Нет заявок — порядок прежний. Кто вызывает: check/tax_asks.rs (ask, open), check/probe_order.rs; тесты.
//! От чего зависит: check/probe_order.rs (Order), check/tax_age_due.rs. Настройки: нет.

use std::collections::{BTreeSet, HashSet};

use alloy_primitives::Address;
use chrono::{DateTime, Utc};

use super::super::pools::listen::Pools;
use super::probe_order::Order;
use super::tax_age_due::{checked, rank};

/// Заявки прохода, ещё не выданные: (повторная ли, ярус, время замера, адрес).
#[derive(Default)]
pub struct Front {
    list: BTreeSet<(bool, u8, i64, Address)>,
    /// Монеты, уже выданные по заявке в этом проходе.
    given: HashSet<Address>,
    /// Последней выдана повторная заявка — следующая повторная ждёт обычную монету.
    held: bool,
}

impl Front {
    /// Следующая заявка; `alone` — обычных монет не осталось. None — нет или повторная ждёт. Ошибок нет.
    pub(super) fn take(&mut self, alone: bool) -> Option<Address> {
        let x = self.list.first().copied().filter(|x| !x.0 || !self.held || alone)?;
        self.list.remove(&x);
        self.given.insert(x.3);
        self.held |= x.0;
        Some(x.3)
    }

    /// Выдана обычная монета. Ошибок нет.
    pub(super) fn usual(&mut self) {
        self.held = false;
    }

    /// Монеты ждущих заявок. Ошибок нет.
    pub(super) fn coins(&self) -> impl Iterator<Item = &Address> {
        self.list.iter().map(|x| &x.3)
    }
}

impl Order {
    /// Заявки — в начало порядка (см. шапку). Принимает: окружение, монеты (адрес, тикер). Ошибок нет.
    pub fn ask(&mut self, p: &Pools, coins: &[(Address, String)]) {
        for (a, t) in coins {
            if self.front.coins().any(|x| x == a) {
                continue;
            }
            let at = rank(checked(&p.checks, a));
            let tier = self.tier.entry(*a).or_insert((0, at));
            let key = (self.front.given.contains(a), tier.0, at, *a);
            tier.0 = 0;
            self.ticker.insert(*a, t.clone());
            self.left.retain(|x| x.2 != *a);
            self.retried.insert(*a);
            self.front.list.insert(key);
        }
    }

    /// Сколько обычных (не по заявке) монет ещё не посещено. Ошибок нет.
    pub fn open(&self) -> usize {
        let asked = self.front.coins().filter(|a| !self.done.contains(*a)).count();
        self.tier.len().saturating_sub(self.done.len() + asked)
    }

    /// Б2 критики: появился повтор по сроку — не посещённые монеты без замера в ярус 0 (ранг MIN — раньше повторов).
    pub(super) fn raise(&mut self) {
        if std::mem::replace(&mut self.raised, true) {
            return;
        }
        let low: Vec<(u8, i64, Address)> = self.left.iter().filter(|x| x.0 > 0 && x.1 == i64::MIN).copied().collect();
        for x in low {
            self.left.remove(&x);
            self.left.insert((0, x.1, x.2));
        }
    }

    /// Б3 критики: не посещённая монета с замером дошла до запаса срока — в ярус 0 (иначе повторы идут раньше неё, а её
    /// замер стареет). Смотрит только самые старые каждого яруса. Ошибок нет.
    pub(super) fn raise_due(&mut self, now: DateTime<Utc>) {
        let Some(l) = self.age else { return };
        let old = |x: &&(u8, i64, Address)| DateTime::from_timestamp(x.1, 0).is_some_and(|t| l.due(t, now));
        let tier = |n: u8| (n, i64::MIN + 1, Address::ZERO)..(n + 1, i64::MIN, Address::ZERO);
        let up: Vec<_> = (1..=2).flat_map(|n| self.left.range(tier(n)).take_while(old)).copied().collect();
        if !up.is_empty() {
            self.raise();
        }
        for (n, r, a) in up {
            self.left.remove(&(n, r, a));
            self.left.insert((0, r, a));
            self.retried.insert(a);
            if let Some(t) = self.tier.get_mut(&a) {
                t.0 = 0;
            }
        }
    }
}
