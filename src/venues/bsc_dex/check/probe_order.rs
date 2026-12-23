//! Файл: venues/bsc_dex/check/probe_order.rs
//! Что делает: решение 583 (часть B) — порядок монет одного прохода налогов (вынесено из check/probe_want.rs, правка
//! судьи 19.12 по живому факту 8792 15:23). Ключ монеты — (ярус, время замера, адрес) среди НЕ посещённых:
//! - ярус 0 — монета пула «ждёт» отобранного круга, отказ графа «не измерен», факт с диска не годен (probe_want.rs) и
//!   монета, которой до tax.max_age_s осталось меньше запаса (check/tax_age_due.rs); 1 — рёбра графа; 2 — прочие;
//! - внутри яруса — самый старый checked_at первым (нет замера — первее всех), затем адрес.
//!
//! Б2 критики: при монетах «на сроке» монеты без замера — тоже ярус 0 и раньше них (ранг MIN). Сбой головы — остаток =
//! не посещённые (Н7). Снимок «ждёт» сменился: не посещённая монета — в ярус 0, посещённая — в again («Перепроверить»).
//! Замер дошёл до запаса во время прохода (Б3 критики): не посещённая монета — в ярус 0; посещённая — снова, не больше
//! одного раза за проход, монеты первой проверки — нет (М3). Не посещённых нет — проход кончен: повторы его не продлевают
//! (очередь «Перепроверить» ждёт конца прохода), оставшихся «на сроке» берёт цикл между проходами (tax_age_due.rs step).
//! Заявки очереди «Перепроверить» во время прохода (М12) — раньше всех, check/probe_asks.rs.
//! Кто вызывает: check/tax_pass.rs; тесты.
//! От чего зависит: check/probe_want.rs (Want, edges), check/tax_age_due.rs, quote/graph_log.rs (failing), pools/listen.rs.
//! Настройки: через tax_age_due.rs — tax.max_age_s, check.recheck_reserve_k.

use std::collections::{BTreeSet, HashMap, HashSet};

use alloy_primitives::Address;
use chrono::{DateTime, Utc};

use super::super::pools::listen::Pools;
use super::probe_asks::Front;
use super::tax_age_due::{self, Limits, checked, rank};

/// Порядок монет одного прохода (см. шапку).
pub struct Order {
    pub(super) left: BTreeSet<(u8, i64, Address)>,
    pub(super) tier: HashMap<Address, (u8, i64)>,
    pub(super) ticker: HashMap<Address, String>,
    pub(super) done: HashSet<Address>,
    /// Заявки «перепроверить сейчас», пришедшие во время прохода (М12, check/probe_asks.rs).
    pub(super) front: Front,
    version: u64,
    pub(super) age: Option<Limits>,
    /// Монеты, уже поставленные по сроку в этом проходе (не больше одного раза на монету, Б3).
    pub(super) retried: HashSet<Address>,
    /// Посещённые монеты по времени замера (самый старый первым) и выданные, чей новый замер ещё не пришёл (с замером на
    /// момент выдачи): при пачках H проба монеты кончается после выдачи следующих — в очередь по возрасту монета идёт,
    /// только когда её замер сменился (не пробуется дважды в одной пачке).
    by_age: BTreeSet<(i64, Address)>,
    pending: Vec<(Address, Option<i64>)>,
    /// М3 критики: монеты первой проверки — без повтора по сроку в этом проходе (их Disk-факты перепроверяет цикл после
    /// первого прохода, check/tax_cycle_steps.rs).
    keep: HashSet<Address>,
    /// Монеты без замера уже подняты в ярус 0 (есть повторы по сроку).
    pub(super) raised: bool,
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
        let age = tax_age_due::limits(&p.ctx, &p.checks, list.len());
        let due_of = |a: &Address| age.zip(checked(&p.checks, a)).is_some_and(|(l, at)| l.due(at, now));
        // Б2 критики: монеты без замера не ниже повторов — есть «на сроке», без замера тоже ярус 0 (и первыми: ранг MIN).
        let any_due = ticker.keys().any(&due_of);
        let (mut tier, mut retried) = (HashMap::new(), HashSet::new());
        for (a, t) in &ticker {
            let at = checked(&p.checks, a);
            let due = due_of(a) || (any_due && at.is_none());
            if due && at.is_some() {
                // Уже на сроке — проба в этом проходе; второй раз по сроку в нём не ставится.
                retried.insert(*a);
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
        let (keep, raised) = (HashSet::new(), any_due);
        let (front, pending, version) = (Front::default(), Vec::new(), wait.version);
        Order { left, tier, ticker, done, front, version, age, retried, by_age, pending, keep, raised, again }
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
        self.raise_due(now);
        // Требование судьи 19.12: посещённая монета дошла до запаса срока — снова в этот же проход, ярусом 0.
        // Без обхода всех посещённых: очередь по времени замера, проверяется только самая старая.
        let checks = &p.checks;
        let by_age = &mut self.by_age;
        self.pending.retain(|(a, was)| match checked(checks, a).map(|t| t.timestamp()) {
            Some(ts) if Some(ts) != *was => {
                by_age.insert((ts, *a));
                false
            }
            _ => true,
        });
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
                Some(_) if !self.keep.contains(&a) && self.retried.insert(a) => {
                    self.raise();
                    self.left.insert((0, ts, a));
                }
                _ => {}
            }
        }
        // М12: заявки — первыми. Б3 критики: не посещённых нет — проход кончен; оставшиеся повторы берёт цикл между
        // проходами (tax_age_due.rs step).
        let open = self.open();
        let a = match self.front.take(open == 0) {
            Some(a) => a,
            None if open == 0 => return None,
            None => {
                self.front.usual();
                self.left.pop_first()?.2
            }
        };
        self.done.insert(a);
        self.pending.push((a, checked(&p.checks, &a).map(|t| t.timestamp())));
        Some((a, self.ticker.get(&a).cloned().unwrap_or_default()))
    }

    /// М3 критики: монеты первой проверки (tax_pass.rs firsts) не повторяются по сроку в этом проходе. Ошибок нет.
    pub fn first_checks(&mut self, firsts: &HashSet<Address>) {
        self.keep = firsts.clone();
    }

    /// Не посещённые монеты (остаток при сбое головы), в порядке ярусов и возраста. Ошибок нет.
    pub fn rest(&self) -> Vec<(Address, String)> {
        let name = |a: &Address| self.ticker.get(a).cloned().unwrap_or_default();
        self.front.coins().chain(self.left.iter().map(|x| &x.2)).map(|a| (*a, name(a))).collect()
    }

    /// Сколько монет в проходе всего. Ошибок нет.
    pub fn total(&self) -> usize {
        self.tier.len()
    }
}
