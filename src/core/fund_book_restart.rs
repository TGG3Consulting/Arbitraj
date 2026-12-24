//! Файл: core/fund_book_restart.rs
//! Что делает: решение 577 после перезапуска. (Б1) Шаги, прерванные перезапуском (Moving, Withdrawing), сразу — «итог
//! неизвестен» (до сверки деньги записи не двигаются: P6/P7 и вывод их не берут); затем сверка: вывод — по точной
//! своей метке в истории выводов биржи (контракт resolve_withdraw: KuCoin remark, OKX clientId, Bitget clientOid —
//! метка записана в книге до POST), найден — запись закрыта; перевод — поиском в истории (transfer_lookup). Не найдено
//! или поиска нет — остаётся Unknown, тревога fund.step_unknown с кнопкой. (В15) Зачисление на торговый по ноге,
//! начатой до перезапуска, без записи в книге (запись могла не дойти до базы): перевод только при «свободно на счёте-
//! источнике − своё других записей − резерв других сделок ≥ сумма», иначе Unknown и тревога. Решение 633: нога — и возврат USDT
//! закрытой сделки, и перевод USDT вне сделки, чей приход бот нашёл после перезапуска. Площадка ничего не перекладывает (DEX,
//! venue.deposit_to_spot не включена) — проверять нечего; счёт-источник пуст, а на торговом сумма есть — деньги уже там.
//! Кто вызывает: core/ledger_load.rs (note_resumed), core/fund_book_flush.rs (start: mark_interrupted, reconcile), core/transfer_credit.rs (credit_covers),
//! core/fund_book_cmd.rs (settle_withdraw).
//! От чего зависит: gateway/fund_book*.rs, gateway/contract.rs (resolve_withdraw, account_balances, account_role),
//! cash_return_hold.rs, quote_unit.rs, fund_book_alert.rs.
//! Настройки: venue.deposit_to_spot (площадка получателя).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use rust_decimal::Decimal;

use crate::core::types::{VenueId, WithdrawRequest};
use crate::gateway::contract::{AccountRole, Venue, VenueKind};
use crate::gateway::fund_book::{self, Dest, Key, Step};
use crate::gateway::pending::PendingRef;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::{Core, lk};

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

/// Перекладывает ли площадка зачисленное на торговый счёт: биржа с включённой venue.deposit_to_spot. Ошибок нет: не задана — нет.
fn moves(core: &Core, gw: &Arc<dyn Venue>, venue: &VenueId) -> bool {
    let at = At { venue: Some(&venue.0), coin: None };
    gw.kind() == VenueKind::Cex && core.inner.deps.settings.flag("venue.deposit_to_spot", at).unwrap_or(false)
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

/// В15: зачисление ноги сделки, пережившей перезапуск, без записи книги — хватает ли на счёте-источнике своих денег.
/// Принимает: ядро, шлюз, ногу, площадку, тикер, сумму. Возвращает: true — переводить можно (нога начата в этом запуске — без
/// проверки); false — не переводить: Unknown и тревога, или деньги уже на торговом (журнал). Ошибок нет.
pub async fn credit_covers(
    core: &Core,
    gw: &Arc<dyn Venue>,
    (deal, venue): (&str, &VenueId),
    ticker: &str,
    amount: Decimal,
) -> bool {
    let resumed = lk(&RESUMED).get(&id_of(core)).is_some_and(|s| s.contains(deal));
    if !resumed || !moves(core, gw, venue) {
        return true;
    }
    let key = Key { relay: format!("{deal}:in"), venue: venue.0.clone(), ticker: ticker.into() };
    let why = match gw.account_balances().await {
        Err(e) => format!("баланс счёта-источника не прочитан: {}", e.message),
        Ok(rows) => {
            let on = |role: AccountRole| -> Decimal {
                let rows = rows.iter().filter(|r| r.error.is_none() && gw.account_role(&r.account) == role);
                rows.flat_map(|r| &r.balances).filter(|b| b.asset == ticker).map(|b| b.free).sum()
            };
            let free = on(AccountRole::ToTrading);
            let seen = rows.iter().all(|r| r.error.is_none()) && rows.iter().any(|r| gw.account_role(&r.account) == AccountRole::ToTrading);
            if free.is_zero() && seen && on(AccountRole::Trading) >= amount {
                let text = format!("{deal}: {amount} {ticker} уже на торговом счёте — на счёте зачисления пусто, перекладывать нечего");
                core.inner.deps.log(Level::Info, "core.transfer_to_trading", Some(&venue.0), text, None).await;
                return false;
            }
            let Ok(others) = fund_book::others(&key, Dest::WithdrawAcc) else {
                return false;
            };
            let reserved = if super::quote_unit::of(core, venue) == ticker {
                super::cash_return_hold::held_except(core, venue, None, Some(deal)).amount
            } else {
                Decimal::ZERO
            };
            if free - others - reserved >= amount {
                return true;
            }
            format!("после перезапуска: на счёте-источнике {free}, своё других {others}, резерв других {reserved} < {amount}")
        }
    };
    let _ = fund_book::set(&key, |_| Some(Step::Unknown { last: Box::new(Step::Done), why }));
    super::fund_book_alert::raise(core, &key, "").await;
    false
}
