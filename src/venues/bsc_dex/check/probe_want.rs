//! Файл: venues/bsc_dex/check/probe_want.rs
//! Что делает: решение 583 (часть B, суд п. 2; Н6, Н7) — приоритет пробы налогов. Раньше проход шёл по монетам в порядке
//! HashMap (tax_cycle.rs) и пулы, нужные отобранным кругам DEX ↔ DEX и графу CEX ↔ DEX, ждали своей очереди часами
//! (Ethereum: проба — класс Check очереди узла). Теперь порядок прохода — ярусы:
//! - 0 — пулы «ждёт» из отобранных кругов DEX ↔ DEX (сверки нет, газ или налог стороны не измерен; quote/cycle_grade.rs —
//!   пишет только cycle_scan.rs, снимок ArcSwap с номером); монеты, у которых граф CEX ↔ DEX отказал «… не измерен …»
//!   (quote/graph_log.rs failing: ключ — тикер, берутся все адреса тикера: лишняя монета лишь раньше пробуется);
//!   и монеты пулов с несовпавшим тождеством или истёкшим Disk-фактом (решение 583 A, check/facts_restore.rs);
//! - 1 — пулы-рёбра графа маршрутов (снимок графа на начало прохода, только для прохода больше одной монеты);
//! - 2 — прочие.
//!
//! Монета (Order): следующая — по (наименьший ярус её пулов, адрес) среди НЕ посещённых; каждая — ровно раз за проход;
//! сбой головы — остаток = не посещённые (Н7, вместо list[i..]). Снимок «ждёт» сменился во время прохода: не посещённая
//! монета поднимается в ярус 0 на следующем выборе; уже посещённая с новым пулом яруса 0 — в «Перепроверить» (again),
//! не ждёт полного прохода tax.recheck_interval_s. Приоритет — только порядок: вердикты и пороги прежние.
//! Пулы монеты в пробе (taxes.rs) — (ярус пула, V2 → V3 → V4 решение 39, прежний порядок): pool_tier.
//! Кто вызывает: check/tax_pass.rs (Order), check/taxes.rs и check/taxes_util.rs (pool_tier, edge), quote/cycle_scan.rs
//! (set_wait), check/tax_progress.rs (число ждущих).
//! От чего зависит: pools/graph_read.rs (снимок графа), quote/graph_log.rs (failing), check/state.rs (Checks::want).
//! Настройки: нет (порядок; граф — через свои настройки).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use alloy_primitives::Address;
use arc_swap::ArcSwap;

use crate::core::types::PoolRef;

use super::super::pools::listen::Pools;

/// Снимок «ждёт» из отобранных кругов: номер (растёт при смене набора), пулы и их монеты.
#[derive(Default)]
pub struct Snap {
    pub version: u64,
    pub pools: HashSet<PoolRef>,
    pub coins: HashSet<Address>,
}

/// Приоритет пробы площадки: «ждёт» из отбора кругов и рёбра графа (общие для прохода налогов и котировки).
#[derive(Default)]
pub struct Want {
    wait: ArcSwap<Snap>,
    edges: ArcSwap<HashSet<PoolRef>>,
}

impl Want {
    /// Пишет пулы «ждёт» отобранных кругов (только cycle_scan.rs): тот же набор — номер не меняется. Принимает: пары
    /// (пул, монета пула). Ошибок нет.
    pub fn set_wait(&self, list: Vec<(PoolRef, Address)>) {
        let now = self.wait.load();
        let pools: HashSet<PoolRef> = list.iter().map(|(r, _)| r.clone()).collect();
        if pools == now.pools {
            return;
        }
        let coins = list.into_iter().map(|(_, c)| c).collect();
        let version = now.version + 1;
        self.wait.store(Arc::new(Snap { version, pools, coins }));
    }

    /// Снимок «ждёт». Ошибок нет.
    pub fn wait(&self) -> Arc<Snap> {
        self.wait.load_full()
    }

    /// Пул — ребро графа маршрутов (снимок последнего прохода больше одной монеты). Ошибок нет.
    pub fn edge(&self, r: &PoolRef) -> bool {
        self.edges.load().contains(r)
    }

    /// Ярус пула: 0 — «ждёт» отобранного круга, 1 — ребро графа, 2 — прочий. Ошибок нет.
    pub fn pool_tier(&self, r: &PoolRef) -> u8 {
        if self.wait.load().pools.contains(r) {
            0
        } else if self.edge(r) {
            1
        } else {
            2
        }
    }
}

/// Порядок монет одного прохода (см. шапку).
pub struct Order {
    left: BTreeSet<(u8, Address)>,
    tier: HashMap<Address, u8>,
    ticker: HashMap<Address, String>,
    done: HashSet<Address>,
    version: u64,
    /// Посещённые монеты, у которых во время прохода появился пул яруса 0, — в «Перепроверить» (tax_cycle.rs).
    pub again: Vec<Address>,
}

impl Order {
    /// Порядок для списка монет. Проход больше одной монеты — рёбра графа заново (снимок графа; не построился — рёбра
    /// прежние). Принимает: окружение, монеты, USDT. Ошибок нет.
    pub async fn new(p: &Pools, list: &[(Address, String)], usdt: Address) -> Order {
        let want = p.checks.want();
        if list.len() > 1 {
            edges(p, usdt, want).await;
        }
        let ticker: HashMap<Address, String> = list.iter().cloned().collect();
        let failing = super::super::quote::graph_log::failing(p.ctx.journal.db().id(), &p.ctx.venue().0);
        let wait = want.wait();
        let mut tier = HashMap::new();
        for (a, t) in &ticker {
            let pools = p.reg.by_coin(a);
            let n = if wait.coins.contains(a) || failing.contains(t) || p.checks.facts().stale(a) {
                0
            } else if pools.iter().any(|e| want.edge(&e.pool.reference)) {
                1
            } else {
                2
            };
            tier.insert(*a, n);
        }
        let left = tier.iter().map(|(a, n)| (*n, *a)).collect();
        let (done, again) = (HashSet::new(), Vec::new());
        Order { left, tier, ticker, done, version: wait.version, again }
    }

    /// Следующая монета: снимок «ждёт» сменился — не посещённые его монеты в ярус 0, посещённые — в again. Принимает:
    /// окружение. Возвращает: монету или None — все посещены. Ошибок нет.
    pub fn next(&mut self, p: &Pools) -> Option<(Address, String)> {
        let wait = p.checks.want().wait();
        if wait.version != self.version {
            self.version = wait.version;
            for a in &wait.coins {
                if self.done.contains(a) {
                    if !self.again.contains(a) {
                        self.again.push(*a);
                    }
                } else if let Some(n) = self.tier.get_mut(a).filter(|n| **n > 0) {
                    self.left.remove(&(*n, *a));
                    *n = 0;
                    self.left.insert((0, *a));
                }
            }
        }
        let (_, a) = self.left.pop_first()?;
        self.done.insert(a);
        Some((a, self.ticker.get(&a).cloned().unwrap_or_default()))
    }

    /// Не посещённые монеты (остаток при сбое головы), в порядке ярусов. Ошибок нет.
    pub fn rest(&self) -> Vec<(Address, String)> {
        let name = |a: &Address| self.ticker.get(a).cloned().unwrap_or_default();
        self.left.iter().map(|(_, a)| (*a, name(a))).collect()
    }

    /// Сколько монет в проходе всего. Ошибок нет.
    pub fn total(&self) -> usize {
        self.tier.len()
    }
}

/// Рёбра графа маршрутов — в Want (снимок графа как у котировки, pools/graph_read.rs). Ошибок нет: граф не построен —
/// рёбра прежние.
async fn edges(p: &Pools, usdt: Address, want: &Want) {
    let Ok(dec) = p.tokens.decimals(&p.ctx, usdt).await else {
        return;
    };
    let Ok((g, _)) = super::super::pools::graph_read::graph_for(&p.ctx, &p.reg, &p.tokens, dec) else {
        return;
    };
    let set: HashSet<PoolRef> = (0..g.len()).map(|i| g.edge(i).entry.pool.reference.clone()).collect();
    want.edges.store(Arc::new(set));
}

/// Пулы монеты в пробе (taxes.rs): ярус пула, затем прежний порядок V2 → V3 → V4 (taxes_util.rs probe_pools — вид),
/// затем ссылка (текстом, pools/depth_book.rs label). Принимает: приоритет, пулы пробы. Ошибок нет.
pub fn sort_pools(want: &Want, pools: &mut [super::taxes_util::ProbePool]) {
    use crate::core::types::PoolKind;
    pools.sort_by_cached_key(|(e, _)| {
        let kind = match e.pool.kind {
            PoolKind::V2 => 0,
            PoolKind::V3 => 1,
            _ => 2,
        };
        let label = super::super::pools::depth_book::label(&e.pool.reference);
        (want.pool_tier(&e.pool.reference), kind, label)
    });
}
