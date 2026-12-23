//! Файл: venues/bsc_dex/check/recheck.rs
//! Что делает: очереди внеочередных проверок для трёх циклов (налоги, крючки, сверка с квотером) и (решение 401) задачи
//! проб пулов через исполнитель (pass: «Перепроверить», «новые пулы», «налоги монеты проверены» — Queue::add). Кнопка
//! «Перепроверить» (recheck_coins) кладёт в каждую очередь ТОЛЬКО переданные монеты — цикл проверяет их, а не все
//! монеты подписки (иначе одна кнопка запускала проверку сотен монет залпом). Загрузка истории V4 сообщает «новые
//! пулы» — циклы крючков и квотера проверяют пулы без итога. Полный проход — только по расписанию
//! (tax.recheck_interval_s, hooks.recheck_interval_s, dex.quoter_check_s). Запросы к узлу — в общем темпе node/pace.rs.
//! Сигнал хранится (Notify::notify_one): занятый цикл увидит очередь, когда освободится. Кто вызывает: mod.rs
//! (recheck_coins), pools/history_v4.rs (новые пулы), exec/executor/remeasure.rs и exec/ur_remeasure.rs (coins_by — откат
//! продажи выхода), check/tax_asks.rs, check/cycle.rs, check/quoter_cycle.rs (забирают).
//! От чего зависит: alloy-primitives (Address).
//! Решение 211: монеты в очереди — адреса контрактов (раньше тикеры: показное имя монеты может отличаться от тикера
//! пулов и меняться).
//! Решения 247/252, дополнение (Тигран 10.11: согласовано; задача t77): перепроверка налогов после отката продажи
//! выхода «мало на выходе» (exec/executor/remeasure.rs, exec/ur_remeasure.rs) — кошельком сделки: очередь налогов
//! помнит счёт DEX сделки у такой монеты (coins_by), цикл налогов пробует ею (check/tax_cycle.rs). Кошелёк строки
//! «Пробы» и кошелёк сделки — разные адреса (факт t71), налог reflection-монет может зависеть от отправителя и его
//! баланса. Кнопка «Перепроверить», «пул готов» и полный проход — как раньше, кошельком строки «Пробы».
//! t78 (дополнение 10.11, Тигран: согласовано): очередь помнит и id сделки (By) — итог кошелька сделки хранится только
//! для продажи этой сделки (check/deal_taxes.rs); общие налоги монеты та же очередь перепроверяет кошельком «Пробы».
//! Решение 583 (М12): заявка (asks) — монета, которую попросили перепроверить СЕЙЧАС (кнопка, откат продажи выхода); цикл
//! налогов берёт их и внутри прохода, между пачками (check/tax_asks.rs). Взятая заявка помнится (Taken), пока её проба не
//! кончилась и счёт сделки не снят: цикл отменили посреди пачки (пересподписка) — новый цикл возвращает её (restore).
//! Монеты без заявки (add, coins_later) — как раньше, только между проходами. Настроек нет.

use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

/// Чьим кошельком перепроверить налоги монеты после отката продажи выхода: счёт DEX сделки (решение 132) и id сделки
/// (t78: итог — только для продажи этой сделки, check/deal_taxes.rs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct By {
    pub account: String,
    pub deal: String,
}

/// Ждущие проверки: монеты, были ли новые пулы, кошелёк сделки у монеты (только налоги), какие монеты — заявки (М12).
#[derive(Default)]
struct Wait {
    coins: HashSet<Address>,
    new_pools: bool,
    by: HashMap<Address, By>,
    asks: HashSet<Address>,
}

/// М12: взятые циклом налогов заявки, чья проба ещё не кончилась, и счета сделок, ещё не снятые.
#[derive(Default)]
struct Taken {
    asks: HashSet<Address>,
    by: HashMap<Address, By>,
}

/// Монеты очереди, счета сделок и какие монеты — заявки (М12).
pub type Taxes = (HashSet<Address>, HashMap<Address, By>, HashSet<Address>);

/// Очередь одного цикла.
#[derive(Clone, Default)]
pub struct Queue {
    inner: Arc<Mutex<Wait>>,
    taken: Arc<Mutex<Taken>>,
    notify: Arc<Notify>,
}

impl Queue {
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
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let w = std::mem::take(&mut *g);
        (w.coins, w.new_pools, w.by)
    }

    /// М12, цикл налогов: забирает заявки (`whole` — всю очередь) и помнит их до finish и finish_by. Ошибок нет.
    pub fn take_taxes(&self, whole: bool) -> Taxes {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let (asks, by) = (std::mem::take(&mut g.asks), std::mem::take(&mut g.by));
        let coins = if whole {
            g.new_pools = false;
            std::mem::take(&mut g.coins)
        } else {
            g.coins.retain(|a| !asks.contains(a));
            asks.clone()
        };
        let mut t = self.taken.lock().unwrap_or_else(|p| p.into_inner());
        t.asks.extend(asks.iter().copied());
        t.by.extend(by.iter().map(|(a, b)| (*a, b.clone())));
        (coins, by, asks)
    }

    /// М12: проба монеты по взятой заявке кончилась. Ошибок нет.
    pub fn finish(&self, a: &Address) {
        self.taken.lock().unwrap_or_else(|p| p.into_inner()).asks.remove(a);
    }

    /// М12: счёт сделки монеты снят (проверка им дала итог). Ошибок нет.
    pub fn finish_by(&self, a: &Address) {
        self.taken.lock().unwrap_or_else(|p| p.into_inner()).by.remove(a);
    }

    /// М12: заявки прежнего цикла (отменён до конца их пробы) — снова в очередь; более новый счёт не перетирается. Ошибок нет.
    pub fn restore(&self) {
        let old = std::mem::take(&mut *self.taken.lock().unwrap_or_else(|p| p.into_inner()));
        let coins: Vec<Address> = old.asks.iter().chain(old.by.keys()).copied().collect();
        if coins.is_empty() {
            return;
        }
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        g.coins.extend(coins.iter().copied());
        g.asks.extend(coins);
        for (a, b) in old.by {
            g.by.entry(a).or_insert(b);
        }
        drop(g);
        self.notify.notify_one();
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
    fn push(&self, coins: &[Address], new_pools: bool, by: Option<&By>, ask: bool) {
        {
            let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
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

/// Очереди трёх циклов. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Recheck {
    pub taxes: Queue,
    pub hooks: Queue,
    pub quoter: Queue,
    /// Решение 401 (ревью t186, Н2 / Н5): проба пулов менеджера через исполнитель (check/pass_cycle.rs).
    pub pass: Queue,
}

impl Recheck {
    /// Перепроверить эти монеты (налоги, крючки и сверку их пулов). Ошибок нет.
    pub fn coins(&self, coins: &[Address]) {
        self.coins_by(coins, None);
    }

    /// Как coins, налоги — ещё и кошельком сделки `by` (решения 247/252, дополнение 10.11: перепроверка после отката
    /// продажи выхода; t78 — итог кошелька сделки только для её продажи, общие — кошельком «Пробы»); None — как coins.
    /// Крючки и сверка с квотером от кошелька не зависят — как coins. Ошибок нет.
    pub fn coins_by(&self, coins: &[Address], by: Option<By>) {
        self.push(coins, by.as_ref(), true);
    }

    /// Как coins, но налоги — не заявкой (М12), между проходами: весь отбор вселенной (universe_select.rs). Ошибок нет.
    pub fn coins_later(&self, coins: &[Address]) {
        self.push(coins, None, false);
    }

    /// Монеты — во все четыре очереди; счёт сделки и заявка — только налогам. Ошибок нет.
    fn push(&self, coins: &[Address], by: Option<&By>, ask: bool) {
        self.taxes.push(coins, false, by, ask);
        self.hooks.push(coins, false, None, false);
        self.quoter.push(coins, false, None, false);
        self.pass.push(coins, false, None, false);
    }

    /// Подключены новые пулы: проверить пулы без итога (крючки, сверка). Налоги — по сигналу «пул готов». Ошибок нет.
    pub fn new_pools(&self) {
        self.hooks.push(&[], true, None, false);
        self.quoter.push(&[], true, None, false);
        self.pass.push(&[], true, None, false);
    }
}
