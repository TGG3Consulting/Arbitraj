//! Файл: venues/bsc_dex/check/probe_order.rs
//! Что делает: решение 583 (часть B) — порядок монет одного прохода налогов (вынесено из check/probe_want.rs, правка
//! судьи 19.12 по живому факту 8792 15:23). Ключ монеты — (ярус, время замера, адрес) среди НЕ посещённых:
//! - ярус 0 — монета пула «ждёт» отобранного круга, отказ графа «не измерен», факт с диска не годен (probe_want.rs) и
//!   монета, которой до tax.max_age_s осталось меньше запаса (check/tax_age_due.rs); 1 — рёбра графа; 2 — прочие;
//! - внутри яруса — самый старый checked_at первым (нет замера — первее всех), затем адрес.
//!
//! Сбой головы — остаток = не посещённые (Н7). Снимок «ждёт» сменился во время прохода: не посещённая монета поднимается в
//! ярус 0, посещённая — в again («Перепроверить»). Посещённая монета, чей замер дошёл до запаса, пробуется снова в этом же
//! проходе (ярус 0) — один раз на свой checked_at: перепроверка по сроку не ждёт конца прохода (требование судьи).
//! Кто вызывает: check/tax_pass.rs; тесты.
//! От чего зависит: check/probe_want.rs (Want, edges), check/tax_age_due.rs, quote/graph_log.rs (failing), pools/listen.rs.
//! Настройки: через tax_age_due.rs — tax.max_age_s, tax.recheck_interval_s.

use std::collections::{BTreeSet, HashMap, HashSet};

use alloy_primitives::Address;
use chrono::{DateTime, Utc};

use super::super::pools::listen::Pools;
use super::tax_age_due::{self, Limits, checked, rank};

/// Порядок монет одного прохода (см. шапку).
pub struct Order {
    left: BTreeSet<(u8, i64, Address)>,
    tier: HashMap<Address, (u8, i64)>,
    ticker: HashMap<Address, String>,
    done: HashSet<Address>,
    version: u64,
    age: Option<Limits>,
    /// Монеты, уже поставленные снова по сроку, — с их checked_at (один раз на замер).
    retried: HashSet<(Address, i64)>,
    /// Посещённые монеты по времени замера (самый старый первым) и последняя выданная (её замер читается на следующем шаге).
    by_age: BTreeSet<(i64, Address)>,
    last: Option<Address>,
    /// Посещённые монеты, у которых во время прохода появился пул яруса 0, — в «Перепроверить» (tax_cycle.rs).
    pub again: Vec<Address>,
}

impl Order {
    /// Порядок для списка монет (сейчас). Ошибок нет.
    pub async fn new(p: &Pools, list: &[(Address, String)], usdt: Address) -> Order {
        Order::new_at(p, list, usdt, Utc::now()).await
    }

    /// Порядок на момент `now` (тесты прохода во времени). Проход больше одной монеты — рёбра графа заново (снимок графа;
    /// не построился — прежние). Принимает: окружение, монеты, USDT, момент. Ошибок нет.
    pub async fn new_at(p: &Pools, list: &[(Address, String)], usdt: Address, now: DateTime<Utc>) -> Order {
        let want = p.checks.want();
        if list.len() > 1 {
            super::probe_want::edges(p, usdt, want).await;
        }
        let ticker: HashMap<Address, String> = list.iter().cloned().collect();
        let failing = super::super::quote::graph_log::failing(p.ctx.journal.db().id(), &p.ctx.venue().0);
        let wait = want.wait();
        let age = tax_age_due::limits(&p.ctx);
        let (mut tier, mut retried) = (HashMap::new(), HashSet::new());
        for (a, t) in &ticker {
            let at = checked(&p.checks, a);
            let due = age.zip(at).is_some_and(|(l, at)| l.due(at, now));
            if let Some(at) = at.filter(|_| due) {
                // Уже на сроке — проба в этом проходе; не прошла (замер тот же) — второй раз по сроку не ставится.
                retried.insert((*a, at.timestamp()));
            }
            let n = if due || wait.coins.contains(a) || failing.contains(t) || p.checks.facts().stale(a) {
                0
            } else if p.reg.by_coin(a).iter().any(|e| want.edge(&e.pool.reference)) {
                1
            } else {
                2
            };
            tier.insert(*a, (n, rank(at)));
        }
        let left = tier.iter().map(|(a, (n, r))| (*n, *r, *a)).collect();
        let (done, again, by_age) = (HashSet::new(), Vec::new(), BTreeSet::new());
        Order { left, tier, ticker, done, version: wait.version, age, retried, by_age, last: None, again }
    }

    /// Следующая монета (сейчас). Ошибок нет.
    pub fn next(&mut self, p: &Pools) -> Option<(Address, String)> {
        self.next_at(p, Utc::now())
    }

    /// Следующая монета на момент `now` (см. шапку). Возвращает: монету или None — все посещены. Ошибок нет.
    pub fn next_at(&mut self, p: &Pools, now: DateTime<Utc>) -> Option<(Address, String)> {
        let wait = p.checks.want().wait();
        if wait.version != self.version {
            self.version = wait.version;
            for a in &wait.coins {
                if self.done.contains(a) {
                    if !self.again.contains(a) {
                        self.again.push(*a);
                    }
                } else if let Some((n, r)) = self.tier.get_mut(a).filter(|x| x.0 > 0) {
                    self.left.remove(&(*n, *r, *a));
                    *n = 0;
                    self.left.insert((0, *r, *a));
                }
            }
        }
        // Требование судьи 19.12: посещённая монета дошла до запаса срока — снова в этот же проход, ярусом 0.
        // Без обхода всех посещённых: очередь по времени замера, проверяется только самая старая.
        if let Some(a) = self.last.take()
            && let Some(at) = checked(&p.checks, &a)
        {
            self.by_age.insert((at.timestamp(), a));
        }
        while let Some(l) = self.age
            && let Some(&(ts, a)) = self.by_age.first()
            && DateTime::from_timestamp(ts, 0).is_some_and(|t| l.due(t, now))
        {
            self.by_age.pop_first();
            match checked(&p.checks, &a) {
                // Замер обновился другим путём («Перепроверить») — в очередь со своим временем.
                Some(at) if at.timestamp() != ts => {
                    self.by_age.insert((at.timestamp(), a));
                }
                Some(_) if self.retried.insert((a, ts)) => {
                    self.left.insert((0, ts, a));
                }
                _ => {}
            }
        }
        let (_, _, a) = self.left.pop_first()?;
        self.done.insert(a);
        self.last = Some(a);
        Some((a, self.ticker.get(&a).cloned().unwrap_or_default()))
    }

    /// Не посещённые монеты (остаток при сбое головы), в порядке ярусов и возраста. Ошибок нет.
    pub fn rest(&self) -> Vec<(Address, String)> {
        let name = |a: &Address| self.ticker.get(a).cloned().unwrap_or_default();
        self.left.iter().map(|(_, _, a)| (*a, name(a))).collect()
    }

    /// Сколько монет в проходе всего. Ошибок нет.
    pub fn total(&self) -> usize {
        self.tier.len()
    }
}
