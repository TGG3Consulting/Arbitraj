//! Файл: venues/bsc_dex/check/recheck_queue.rs
//! Что делает: очередь одного цикла проверок (вынесено из check/recheck.rs, решение 631): монеты, «новые пулы», счёт сделки у
//! монеты и заявки. Сигнал хранится (Notify::notify_one): занятый цикл увидит очередь, когда освободится.
//! Решение 583 (М12): заявка (asks) — монета, которую попросили перепроверить СЕЙЧАС (кнопка, откат продажи выхода); цикл
//! налогов берёт их и внутри прохода, между пачками (check/tax_asks.rs). Взятая заявка помнится (Taken), пока её проба не
//! кончилась и счёт сделки не снят. Монеты без заявки (add, coins_later) — как раньше, только между проходами.
//! Решение 631: у цикла налогов — номер (begin). Пересподписка рынка запускает новый цикл раньше, чем отменён прежний
//! (resubscribe.rs subscribe_locked). Новый цикл под одним замком становится текущим и возвращает в очередь недоделанные
//! заявки прежнего; прежний с этого мига ничего не забирает (take_taxes пуст, сигнал отдаётся дальше) и чужих заявок не
//! закрывает (finish, finish_by). Заявка поэтому всегда у одного цикла — текущего. Ждать никого не надо.
//!
//! Кто вызывает: check/recheck.rs (Recheck), check/tax_asks.rs (begin, take_taxes, finish*), циклы проверок (take, take_all).
//! От чего зависит: alloy-primitives (Address), tokio (Notify). Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use alloy_primitives::Address;
use tokio::sync::Notify;

/// Чьим кошельком перепроверить налоги монеты после отката продажи выхода: счёт DEX сделки (решение 132) и id сделки
/// (t78: итог — только для продажи этой сделки, check/deal_taxes.rs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct By {
    pub account: String,
    pub deal: String,
}

/// Ждущие проверки: монеты, были ли новые пулы, кошелёк сделки у монеты (только налоги), какие монеты — заявки (М12);
/// взятые заявки и номер текущего цикла налогов (решение 631) — под тем же замком.
#[derive(Default)]
struct Wait {
    coins: HashSet<Address>,
    new_pools: bool,
    by: HashMap<Address, By>,
    asks: HashSet<Address>,
    taken: Taken,
    cycle: u64,
}

/// М12: взятые циклом налогов заявки, чья проба ещё не кончилась, и счета сделок, ещё не снятые.
#[derive(Default)]
struct Taken {
    asks: HashSet<Address>,
    by: HashMap<Address, By>,
}

/// Монеты очереди, счета сделок и какие монеты — заявки (М12).
pub type Taxes = (HashSet<Address>, HashMap<Address, By>, HashSet<Address>);

/// Очередь одного цикла. Дешёво клонируется; `cycle` — номер цикла налогов, которому выдана ручка (begin), None — общая.
#[derive(Clone, Default)]
pub struct Queue {
    inner: Arc<Mutex<Wait>>,
    notify: Arc<Notify>,
    cycle: Option<u64>,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, Wait> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Ручка текущего цикла или общая (не ручка сменённого цикла). Ошибок нет.
    fn mine(&self, g: &Wait) -> bool {
        self.cycle.is_none_or(|c| c == g.cycle)
    }

    /// Ждёт запроса. Ошибок нет.
    pub async fn notified(&self) {
        self.notify.notified().await;
    }

    /// Забирает запрос: адреса монет и были ли новые пулы. Ошибок нет.
    pub fn take(&self) -> (HashSet<Address>, bool) {
        let (coins, new_pools, _) = self.take_all();
        (coins, new_pools)
    }

    /// Забирает запрос целиком: адреса монет, были ли новые пулы и кошелёк сделки у монет, которые надо перепроверить
    /// и кошельком сделки (coins_by). Ошибок нет.
    pub fn take_all(&self) -> (HashSet<Address>, bool, HashMap<Address, By>) {
        let mut g = self.lock();
        g.asks.clear();
        (std::mem::take(&mut g.coins), std::mem::take(&mut g.new_pools), std::mem::take(&mut g.by))
    }

    /// Решение 631: начало цикла налогов (см. шапку). Недоделанные заявки прежнего цикла — снова в очередь, более новый
    /// счёт сделки не перетирается. Возвращает: ручку очереди этого цикла. Ошибок нет.
    pub fn begin(&self) -> Queue {
        let mut g = self.lock();
        g.cycle += 1;
        let cycle = Some(g.cycle);
        let old = std::mem::take(&mut g.taken);
        let coins: Vec<Address> = old.asks.iter().chain(old.by.keys()).copied().collect();
        g.coins.extend(coins.iter().copied());
        g.asks.extend(coins.iter().copied());
        for (a, b) in old.by {
            g.by.entry(a).or_insert(b);
        }
        drop(g);
        if !coins.is_empty() {
            self.notify.notify_one();
        }
        Queue { cycle, ..self.clone() }
    }

    /// Решение 631: цикл этой ручки — текущий (или ручка общая). Ошибок нет.
    pub fn current(&self) -> bool {
        self.mine(&self.lock())
    }

    /// М12, цикл налогов: забирает заявки (`whole` — всю очередь) и помнит их до finish и finish_by. Сменённый цикл не
    /// получает ничего; очередь не пуста — сигнал, который он мог съесть, отдаётся текущему. Ошибок нет.
    pub fn take_taxes(&self, whole: bool) -> Taxes {
        let mut g = self.lock();
        if !self.mine(&g) {
            if !g.coins.is_empty() {
                self.notify.notify_one();
            }
            return Taxes::default();
        }
        let (asks, by) = (std::mem::take(&mut g.asks), std::mem::take(&mut g.by));
        let coins = if whole {
            g.new_pools = false;
            std::mem::take(&mut g.coins)
        } else {
            g.coins.retain(|a| !asks.contains(a));
            asks.clone()
        };
        g.taken.asks.extend(asks.iter().copied());
        g.taken.by.extend(by.iter().map(|(a, b)| (*a, b.clone())));
        (coins, by, asks)
    }

    /// М12: проба монеты по взятой заявке кончилась. Сменённый цикл заявку текущего не закрывает. Ошибок нет.
    pub fn finish(&self, a: &Address) {
        let mut g = self.lock();
        if self.mine(&g) {
            g.taken.asks.remove(a);
        }
    }

    /// М12: счёт сделки монеты снят (проверка им дала итог). Сменённый цикл — как в finish. Ошибок нет.
    pub fn finish_by(&self, a: &Address) {
        let mut g = self.lock();
        if self.mine(&g) {
            g.taken.by.remove(a);
        }
    }

    /// Решение 401 (ревью t186, Н5): монеты, у которых проверены налоги, — пробе пулов через исполнитель
    /// (check/tax_cycle.rs → check/pass_cycle.rs). Ошибок нет.
    pub fn add(&self, coins: &[Address]) {
        if !coins.is_empty() {
            self.push(coins, false, None, false);
        }
    }

    /// Ставит монеты в очередь; `by` — кошелёк сделки (перепроверка и им, итог — для продажи сделки), None — только
    /// кошельком строки «Пробы»; `ask` — заявка (М12). Ошибок нет.
    pub(super) fn push(&self, coins: &[Address], new_pools: bool, by: Option<&By>, ask: bool) {
        {
            let mut g = self.lock();
            g.coins.extend(coins.iter().copied());
            g.new_pools |= new_pools;
            if ask {
                g.asks.extend(coins.iter().copied());
            }
            if let Some(b) = by {
                g.by.extend(coins.iter().map(|a| (*a, b.clone())));
            }
        }
        self.notify.notify_one();
    }
}
