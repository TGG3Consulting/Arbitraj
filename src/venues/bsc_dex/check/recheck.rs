//! Файл: venues/bsc_dex/check/recheck.rs
//! Что делает: очереди внеочередных проверок для трёх циклов (налоги, крючки, сверка с квотером) и (решение 401) задачи
//! проб пулов через исполнитель (pass: «Перепроверить», «новые пулы», «налоги монеты проверены» — Queue::add). Кнопка
//! «Перепроверить» (recheck_coins) кладёт в каждую очередь ТОЛЬКО переданные монеты — цикл проверяет их, а не все
//! монеты подписки (иначе одна кнопка запускала проверку сотен монет залпом). Загрузка истории V4 сообщает «новые
//! пулы» — циклы крючков и квотера проверяют пулы без итога. Полный проход — только по расписанию
//! (tax.recheck_interval_s, hooks.recheck_interval_s, dex.quoter_check_s). Запросы к узлу — в общем темпе node/pace.rs.
//! Сигнал хранится (Notify::notify_one): занятый цикл увидит очередь, когда освободится. Кто вызывает: mod.rs
//! (recheck_coins), pools/history_v4.rs (новые пулы), exec/executor/remeasure.rs и exec/ur_remeasure.rs (sale — откат
//! продажи выхода), check/tax_asks.rs, check/cycle.rs, check/quoter_cycle.rs (забирают).
//! От чего зависит: alloy-primitives (Address), pools/registry.rs (решение 750, sale).
//! Решение 211: монеты в очереди — адреса контрактов (раньше тикеры: показное имя монеты может отличаться от тикера
//! пулов и меняться).
//! Решения 247/252, дополнение (Тигран 10.11: согласовано; задача t77): перепроверка налогов после отката продажи
//! выхода «мало на выходе» (exec/executor/remeasure.rs, exec/ur_remeasure.rs) — кошельком сделки: очередь налогов
//! помнит счёт DEX сделки у такой монеты (coins_by), цикл налогов пробует ею (check/tax_cycle.rs). Кошелёк строки
//! «Пробы» и кошелёк сделки — разные адреса (факт t71), налог reflection-монет может зависеть от отправителя и его
//! баланса. Кнопка «Перепроверить», «пул готов» и полный проход — как раньше, кошельком строки «Пробы».
//! t78 (дополнение 10.11, Тигран: согласовано): очередь помнит и id сделки (By) — итог кошелька сделки хранится только
//! для продажи этой сделки (check/deal_taxes.rs); общие налоги монеты та же очередь перепроверяет кошельком «Пробы».
//! Сама очередь (Queue), заявки (решение 583, М12) и номер цикла налогов (решение 631) — check/recheck_queue.rs.
//! Настроек нет.

use alloy_primitives::Address;

use crate::core::types::DexRoute;

use super::super::pools::registry::Registry;
pub use super::recheck_queue::{By, Queue, Taxes};

/// Очереди трёх циклов. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Recheck {
    pub taxes: Queue,
    pub hooks: Queue,
    pub quoter: Queue,
    /// Решение 401 (ревью t186, Н2 / Н5): проба пулов менеджера через исполнитель (check/pass_cycle.rs).
    pub pass: Queue,
    /// Решение 750: пулы площадки — чьей монетой лежит пул маршрута (sale). Пусто — только сама монета.
    reg: Registry,
}

impl Recheck {
    /// Очереди площадки с её пулами. Ошибок нет.
    pub fn over(reg: Registry) -> Self {
        Recheck { reg, ..Self::default() }
    }

    /// Решение 750: coins_by после отката продажи `coin` «мало на выходе» по маршруту. Проба берёт пулы по монете записи
    /// (check/probe_pools.rs), поэтому пул маршрута, где `coin` — встречный токен, перемеряется монетой своей записи. Ошибок нет.
    pub fn sale(&self, coin: Address, route: Option<&DexRoute>, by: Option<By>) {
        let mut coins = vec![coin];
        for h in route.iter().flat_map(|r| &r.legs).flat_map(|l| &l.hops) {
            if let Some(e) = self.reg.entry(&h.pool)
                && e.usdt == coin
                && !coins.contains(&e.coin)
            {
                coins.push(e.coin);
            }
        }
        self.coins_by(&coins, by);
    }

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
