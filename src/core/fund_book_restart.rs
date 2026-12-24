//! Файл: core/fund_book_restart.rs
//! Что делает: решение 577 после перезапуска. (Б1) Шаги, прерванные перезапуском (Moving, Withdrawing), сразу — «итог
//! неизвестен» (до сверки деньги записи не двигаются: P6/P7 и вывод их не берут); затем сверка: вывод — по точной
//! своей метке в истории выводов биржи (контракт resolve_withdraw: KuCoin remark, OKX clientId, Bitget clientOid —
//! метка записана в книге до POST), найден — запись закрыта; перевод — поиском в истории (transfer_lookup). Не найдено
//! или поиска нет — остаётся Unknown, тревога fund.step_unknown с кнопкой. (В15, решение 633) Зачисление на торговый по ноге,
//! начатой до перезапуска, без записи в книге — fund_book_restart/covers.rs; какие ноги начаты до перезапуска — note_resumed.
//! Кто вызывает: core/ledger_load.rs (note_resumed), core/fund_book_flush.rs (start: mark_interrupted, reconcile),
//! core/transfer_credit.rs (credit_covers), core/fund_book_cmd.rs (settle_withdraw).
//! От чего зависит: covers.rs, gateway/fund_book*.rs, gateway/contract.rs (resolve_withdraw), fund_book_alert.rs.
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use crate::core::types::{VenueId, WithdrawRequest};
use crate::gateway::fund_book::{self, Key, Step};
use crate::gateway::pending::PendingRef;

use super::engine::{Core, lk};

mod covers;

pub use covers::credit_covers;

/// ID ног, начатых до запуска ядра: открытые сделки, возвраты USDT и переводы вне сделок из базы, — по ядру.
static RESUMED: LazyLock<Mutex<HashMap<usize, HashSet<String>>>> = LazyLock::new(Default::default);

fn id_of(core: &Core) -> usize {
    Arc::as_ptr(&core.inner) as usize
}

/// После загрузки сделок и до первого поиска приходов (ledger_load.rs): ноги, пережившие перезапуск, — открытые сделки, принятые
/// площадкой возвраты USDT всех сделок («<сделка>u…») и переводы USDT вне сделок («tu…», «u…»). Ошибок нет.
pub fn note_resumed(core: &Core) {
    let mut legs: HashSet<String> = lk(&core.inner.usdt_moves.open).keys().cloned().collect();
    for d in lk(&core.inner.deals).values() {
        legs.extend(d.usdt_accepted.iter().map(|a| a.relay.clone()));
        if d.is_open() {
            legs.insert(d.id.clone());
        }
    }
    lk(&RESUMED).insert(id_of(core), legs);
}

/// Нога начата до запуска ядра. Ошибок нет.
fn resumed(core: &Core, leg: &str) -> bool {
    lk(&RESUMED).get(&id_of(core)).is_some_and(|s| s.contains(leg))
}

/// Прерванные перезапуском шаги записей, загруженных из базы, — Unknown (синхронно, до загрузки сделок).
/// Принимает: ключи из базы. Возвращает: ключи для сверки. Ошибок нет.
pub fn mark_interrupted(loaded: Vec<Key>) -> Vec<Key> {
    let mut keys = Vec::new();
    for k in loaded {
        let Ok(Some(step)) = fund_book::step(&k) else {
            continue;
        };
        if matches!(step, Step::Moving { .. } | Step::Withdrawing { .. }) {
            let _ = fund_book::set(&k, |cur| {
                cur.cloned().map(|last| Step::Unknown { last: Box::new(last), why: "перезапуск во время операции".into() })
            });
        }
        if matches!(fund_book::step(&k), Ok(Some(Step::Unknown { .. }))) {
            keys.push(k);
        }
    }
    keys
}

/// Сверка ключей после перезапуска. Принимает: ядро, ключи. Ошибок нет: не сверено — тревога.
pub async fn reconcile(core: Core, keys: Vec<Key>) {
    for k in keys {
        let r = match fund_book::step(&k) {
            Ok(Some(Step::Unknown { last, .. })) if matches!(*last, Step::Withdrawing { .. }) => settle_withdraw(&core, &k).await,
            Ok(Some(Step::Unknown { last, .. })) if matches!(*last, Step::Moving { .. }) => {
                Box::pin(super::fund_book_cmd::lookup_move(&core, &k)).await
            }
            _ => Err("сверить автоматически нечем".into()),
        };
        if r.is_err() {
            super::fund_book_alert::raise(&core, &k, "").await;
        }
    }
}

/// Сверка вывода по точной метке (контракт resolve_withdraw). Возвращает: текст — вывод найден, запись закрыта.
/// Ошибки: шаг не Withdrawing, нет запроса или метки, не найден, поиска у биржи нет, сбой запроса.
pub async fn settle_withdraw(core: &Core, key: &Key) -> Result<String, String> {
    let Some(Step::Unknown { last, .. }) = fund_book::step(key)? else {
        return Err("записи с неизвестным итогом нет — уже решено".into());
    };
    let Step::Withdrawing { wid_key, req: Some(raw), .. } = *last else {
        return Err("метки вывода или запроса в записи нет — сверьте вручную".into());
    };
    let req: WithdrawRequest = serde_json::from_value(raw).map_err(|e| format!("запрос вывода в записи: {e}"))?;
    let gw = core.inner.deps.gw.get(&VenueId(key.venue.clone())).await.map_err(|e| e.message)?;
    match gw.resolve_withdraw(req, &PendingRef::withdraw(&wid_key)).await {
        Ok(Some(t)) => {
            fund_book::set(key, |_| Some(Step::Done))?;
            Ok(format!("вывод найден по метке {wid_key} (ID {}) — запись закрыта", t.venue_ref))
        }
        Ok(None) => Err(format!("вывод с меткой {wid_key} в истории биржи не найден")),
        Err(e) => Err(format!("поиск вывода по метке {wid_key}: {}", e.message)),
    }
}
