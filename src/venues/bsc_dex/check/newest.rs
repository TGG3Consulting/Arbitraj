//! Файл: venues/bsc_dex/check/newest.rs
//! Что делает: решение 631 — итог проверки, начатой раньше, не затирает итог проверки, начатой позже. При пересподписке рынка
//! прежний цикл налогов ещё жив, когда новый уже идёт (resubscribe.rs subscribe_locked), и его проба может кончиться после
//! пробы нового. Память — начало самого нового ЗАПИСАННОГО замера у пула, монеты и монеты сделки; запись и сверка — под одним
//! замком. У одного цикла замеры идут по порядку — всё пишется, как раньше.
//! - probed: правка фактов пула итогом пробы (Ok или откат); опоздавшая — ничего: ни памяти, ни диска
//!   (facts_record.rs put сверяет ещё раз — перед диском бывает ожидание узла);
//! - tell: вердикт монеты — в память и ядру; опоздавший — ни туда, ни туда (место в канале ждёт, как раньше, порядок событий —
//!   по замеру);
//! - tell_wait: причина ожидания — не вердикт: «новее» не считается и вердикт не заменяет;
//! - put_deal_from: итог кошелька сделки (check/deal_taxes.rs).
//!
//! Кто вызывает: check/taxes_one.rs, check/facts_record.rs, check/tax_pass_apply.rs, check/taxes_util.rs, check/tax_wallet.rs,
//! check/facts_use.rs (Disk.newest).
//! От чего зависит: check/state.rs (Checks), check/deal_taxes.rs, gateway/events.rs. Настройки: нет.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Mutex;
use std::time::Instant;

use alloy_primitives::Address;
use tokio::sync::mpsc::Sender;

use crate::core::types::{CoinCheck, PoolRef};
use crate::gateway::events::MarketEvent;

use super::deal_taxes::DealTax;
use super::state::{Checks, PoolFacts};

/// Начало самого нового записанного замера: по пулу; по монете (id сделки — у итога её кошельком).
#[derive(Default)]
pub struct Newest {
    pools: Mutex<HashMap<PoolRef, Instant>>,
    coins: Mutex<HashMap<(Option<String>, Address), Instant>>,
}

/// Выполняет `write`, если записанный замер `k` начат не позже `start`, и помнит `start`. Возвращает: выполнено ли. Ошибок нет.
fn claim<K: Hash + Eq>(m: &Mutex<HashMap<K, Instant>>, k: K, start: Instant, write: impl FnOnce()) -> bool {
    let mut m = m.lock().unwrap_or_else(|p| p.into_inner());
    if m.get(&k).is_some_and(|t| *t > start) {
        return false;
    }
    write();
    m.insert(k, start);
    true
}

impl Newest {
    /// Выполняет `write`, если не записан замер пула, начатый позже `start`; `start` помнится. Возвращает: выполнено ли.
    /// Ошибок нет.
    pub fn pool(&self, r: &PoolRef, start: Instant, write: impl FnOnce()) -> bool {
        claim(&self.pools, r.clone(), start, write)
    }

    /// Записан ли замер пула, начатый позже `start`. Ошибок нет.
    pub fn late(&self, r: &PoolRef, start: Instant) -> bool {
        self.pools.lock().unwrap_or_else(|p| p.into_inner()).get(r).is_some_and(|t| *t > start)
    }

    /// Был ли в этом процессе свежий замер пула (решение 583, М7). Ошибок нет.
    pub fn has(&self, r: &PoolRef) -> bool {
        self.pools.lock().unwrap_or_else(|p| p.into_inner()).contains_key(r)
    }
}

impl Checks {
    /// Правка фактов пула итогом пробы, начатой в `start` (см. шапку). Возвращает: записано ли. Ошибок нет.
    pub fn probed(&self, r: &PoolRef, start: Instant, f: impl FnOnce(&mut PoolFacts)) -> bool {
        self.update_pool_if(r, |x| self.facts.newest.pool(r, start, || f(x)))
    }

    /// Решение 750: запись пула рынка перевернулась (pools/market_sides.rs) — итоги его сторон стираются: общие, с диска и у сделок;
    /// проба, начатая раньше, уже не запишется. Ошибок нет.
    pub fn flipped(&self, r: &PoolRef) {
        self.probed(r, Instant::now(), |f| *f = PoolFacts::default());
        self.facts.forget(r);
        for t in self.deals.write().unwrap_or_else(|p| p.into_inner()).values_mut() {
            t.pools.remove(r);
        }
    }

    /// Вердикт монеты (прошла, не прошла, «сомнение» Outcome::Doubt) — в память и ядру (см. шапку). Принимает: канал ядра,
    /// начало её проверки, итог. Возвращает: false — канал ядра закрыт. Ошибок нет.
    pub async fn tell(&self, out: &Sender<MarketEvent>, start: Instant, c: CoinCheck) -> bool {
        let Some(coin) = c.asset.contract else { return true };
        let coins = &self.facts.newest.coins;
        if !claim(coins, (None, coin), start, || self.set_coin(c.clone())) {
            return true;
        }
        let Ok(slot) = out.reserve().await else { return false };
        claim(coins, (None, coin), start, || slot.send(MarketEvent::CoinCheck(c)));
        true
    }

    /// Причина ожидания монеты (сбой узла, нет пула, не задана настройка) — в память и ядру. Это не вердикт: места «самого
    /// нового» не занимает (готовый вердикт прежнего цикла запишется и после неё) и записанный вердикт не заменяет.
    /// Принимает: канал ядра, проверку с NotChecked и причиной. Ошибок нет.
    pub async fn tell_wait(&self, out: &Sender<MarketEvent>, c: CoinCheck) {
        let Some(coin) = c.asset.contract else { return };
        if !self.unless_known(&coin, || self.set_coin(c.clone())) {
            return;
        }
        let Ok(slot) = out.reserve().await else { return };
        self.unless_known(&coin, || slot.send(MarketEvent::CoinCheck(c)));
    }

    /// Выполняет `write` под замком вердиктов, если вердикта у монеты нет. Возвращает: выполнено ли. Ошибок нет.
    fn unless_known(&self, coin: &Address, write: impl FnOnce()) -> bool {
        let _turn = self.facts.newest.coins.lock().unwrap_or_else(|p| p.into_inner());
        let free = !super::taxes_util::keeps(&self.coin(coin).map(|c| c.taxes), false);
        if free {
            write();
        }
        free
    }

    /// Итог монеты кошельком сделки (put_deal), если проверка, начатая позже, его ещё не записала. Ошибок нет.
    pub fn put_deal_from(&self, start: Instant, deal: &str, coin: Address, t: DealTax) -> bool {
        let key = (Some(deal.to_string()), coin);
        claim(&self.facts.newest.coins, key, start, || self.put_deal(deal, coin, t))
    }
}
