//! Файл: venues/bsc_dex/check/facts_writer.rs
//! Что делает: решение 583 (часть A; суд Б4, Н13) — единственный писатель фактов пробы на диск (venue_state, виды
//! pool_facts и token_gas; один у рынка площадки и один у её вселенной, решение 631). Карта «пул → последний факт» + Notify, без канала и ёмкостей: каждая
//! свежая проба кладёт факт (последний побеждает, R3), откат (Gone) — тем же путём; писатель забирает всё, ставит хэши кода
//! (facts_disk.rs hashes; память хэшей на процесс — код по адресу не меняется) и пишет одной транзакцией (merge_many: строку новее
//! своей — из другого писателя — не заменяет, check/facts_merge.rs).
//! Карта очищается только после успешной записи (снимаются записанные с тем же at, более новые остаются) — отмена
//! писателя посреди хэшей или записи ничего не теряет (В1 критики); ошибка — запись в журнал (одна на причину) и повтор
//! через tax.retry_s.
//! Записей не больше числа пулов (строки не удаляются: другой факт пула — тот же upsert).
//! Кто вызывает: check/facts_use.rs (Disk.writer), check/taxes.rs (через record), check/tax_cycle.rs (start).
//! От чего зависит: storage/venue_state.rs, check/facts_disk.rs, check/facts_merge.rs, pools/listen.rs (Pools).
//! Настройки: tax.retry_s (повтор после ошибки, вся система); через facts_disk.rs — dex.verify_batch.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use alloy_primitives::{Address, B256};
use tokio::sync::Notify;

use crate::core::types::PoolRef;
use crate::gateway::urgency::{Urgency, scope};
use crate::storage::journal::Level;
use crate::storage::venue_state;

use super::super::pools::listen::Pools;
use super::facts_disk::{self, Fact, TokenGas};
use super::facts_merge;

/// Копия ждущих записи: факты пулов и газ перевода токенов.
pub type Pending = (Vec<(PoolRef, Fact)>, Vec<(Address, TokenGas)>);

/// Карта писателя.
#[derive(Default)]
pub struct Map {
    pools: Mutex<HashMap<PoolRef, Fact>>,
    gas: Mutex<HashMap<Address, TokenGas>>,
    hashes: Mutex<HashMap<Address, B256>>,
    notify: Notify,
}

impl Map {
    /// Кладёт факт пула (последний побеждает). Ошибок нет.
    pub fn put(&self, r: PoolRef, f: Fact) {
        self.pools.lock().unwrap_or_else(|p| p.into_inner()).insert(r, f);
        self.notify.notify_one();
    }

    /// Кладёт газ перевода токена. Ошибок нет.
    pub fn put_gas(&self, t: Address, g: TokenGas) {
        self.gas.lock().unwrap_or_else(|p| p.into_inner()).insert(t, g);
        self.notify.notify_one();
    }

    /// Сколько фактов пулов ждут записи. Ошибок нет.
    pub fn len(&self) -> usize {
        self.pools.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    /// Пусто ли (ничего не ждёт записи). Ошибок нет.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// В1 критики: КОПИЯ ждущих записи (карта не очищается до успешной записи — отмена писателя ничего не теряет).
    /// Ошибок нет.
    pub fn copy(&self) -> Pending {
        let pools = self.pools.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|(r, f)| (r.clone(), f.clone())).collect();
        let gas = self.gas.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|(t, g)| (*t, g.clone())).collect();
        (pools, gas)
    }

    /// После успешной записи: из карты снимаются ровно записанные (то же at); более новые остаются (R3). Ошибок нет.
    pub fn written(&self, pools: &[(PoolRef, Fact)], gas: &[(Address, TokenGas)]) {
        let mut m = self.pools.lock().unwrap_or_else(|p| p.into_inner());
        for (r, f) in pools {
            if m.get(r).is_some_and(|x| x.at == f.at) {
                m.remove(r);
            }
        }
        drop(m);
        let mut g = self.gas.lock().unwrap_or_else(|p| p.into_inner());
        for (t, x) in gas {
            if g.get(t).is_some_and(|y| y.at == x.at) {
                g.remove(t);
            }
        }
    }

    /// Ставит хэши: из памяти, недостающие — одним запросом (facts_disk.rs hashes). Ошибки: как hashes.
    async fn fill(&self, p: &Pools, list: &mut [(PoolRef, Fact)]) -> crate::gateway::errors::GatewayResult<()> {
        let want: Vec<Address> = {
            let known = self.hashes.lock().unwrap_or_else(|p| p.into_inner());
            let mut w: Vec<Address> =
                list.iter().flat_map(|(_, f)| f.id.hashes.keys().copied()).filter(|a| !known.contains_key(a)).collect();
            w.sort();
            w.dedup();
            w
        };
        if !want.is_empty() {
            let got = facts_disk::hashes(&p.ctx, &want).await?;
            self.hashes.lock().unwrap_or_else(|p| p.into_inner()).extend(got);
        }
        let known = self.hashes.lock().unwrap_or_else(|p| p.into_inner());
        for (_, f) in list.iter_mut() {
            let keys: Vec<Address> = f.id.hashes.keys().copied().collect();
            f.id.hashes = keys.into_iter().filter_map(|a| known.get(&a).map(|h| (a, *h))).collect::<BTreeMap<_, _>>();
        }
        Ok(())
    }

    /// Хэш кода адреса из памяти процесса. Ошибок нет.
    pub fn hash(&self, a: &Address) -> Option<B256> {
        self.hashes.lock().unwrap_or_else(|p| p.into_inner()).get(a).copied()
    }

    /// Память хэшей процесса (подъём сверяет с ними). Ошибок нет.
    pub fn remember(&self, got: &BTreeMap<Address, B256>) {
        self.hashes.lock().unwrap_or_else(|p| p.into_inner()).extend(got.iter().map(|(a, h)| (*a, *h)));
    }
}

/// Задача писателя; при сбросе — снимается (карта в Checks живёт дальше, новый писатель заберёт её).
pub struct Guard(tokio::task::JoinHandle<()>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Запуск писателя рынка или вселенной (класс Check очереди узла — хэши). Принимает: окружение. Ошибок нет.
pub fn start(p: &Pools) -> Guard {
    Guard(tokio::spawn(scope(Urgency::Check, run(p.clone()))))
}

/// Цикл писателя (см. шапку). В1 критики: карта очищается только после успешной записи (отмена посреди хэшей или записи
/// ничего не теряет); после ошибки писатель будит себя сам через tax.retry_s (не ждёт следующей пробы). Ошибок нет.
async fn run(p: Pools) {
    let disk = p.checks.facts();
    let mut said = String::new();
    // Первый шаг — без ожидания: прежний писатель мог съесть сигнал и быть отменён до записи (карта при этом полна).
    let mut retry: Option<std::time::Duration> = Some(std::time::Duration::ZERO);
    loop {
        match retry.take() {
            Some(d) => tokio::select! {
                _ = disk.writer.notify.notified() => {}
                _ = tokio::time::sleep(d) => {}
            },
            None => disk.writer.notify.notified().await,
        }
        let (mut pools, gas) = disk.writer.copy();
        if pools.is_empty() && gas.is_empty() {
            continue;
        }
        let written = pools.clone();
        let res = match disk.writer.fill(&p, &mut pools).await {
            Ok(()) => save(&p, &pools, &gas).await,
            Err(e) => Err(e.message),
        };
        match res {
            Ok(()) => disk.writer.written(&written, &gas),
            Err(why) => {
                if why != said {
                    let msg = format!("факты пробы на диск не записаны ({}): {why}", facts_disk::KIND);
                    p.ctx.log(Level::Error, "dex.check_facts", msg, None).await;
                    said = why;
                }
                retry = p.ctx.settings.integer("tax.retry_s", crate::settings::read::At::default()).ok().map(std::time::Duration::from_secs);
            }
        }
    }
}

/// Запись одной транзакцией на вид. Ошибки: база, JSON (текст).
async fn save(p: &Pools, pools: &[(PoolRef, Fact)], gas: &[(Address, TokenGas)]) -> Result<(), String> {
    let db = p.ctx.journal.db();
    let (market, age) = (p.checks.peer().is_none(), p.checks.facts().max_age_s.load(std::sync::atomic::Ordering::Acquire));
    let mut a = Vec::new();
    for (r, f) in pools {
        a.push((serde_json::to_string(r).map_err(|e| e.to_string())?, serde_json::to_string(f).map_err(|e| e.to_string())?));
    }
    let b: Vec<(String, String)> = gas
        .iter()
        .filter_map(|(t, g)| Some((format!("{t:#x}"), serde_json::to_string(g).ok()?)))
        .collect();
    if !a.is_empty() {
        venue_state::merge_many(db, p.ctx.place.id, facts_disk::KIND, a, move |o, n| facts_merge::pool(market, age, o, n)).await.map_err(|e| e.to_string())?;
    }
    if !b.is_empty() {
        venue_state::merge_many(db, p.ctx.place.id, facts_disk::GAS_KIND, b, facts_merge::gas).await.map_err(|e| e.to_string())?;
    }
    Ok(())
}
