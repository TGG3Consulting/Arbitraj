//! Файл: core/withdraw_recovery/wakes.rs
//! Что делает: решение 695 — что будит открытую сверку, кроме кнопки и повторов: событие баланса биржи, конец другой сделки той же монеты,
//! конец ожидавшего ручного действия, запуск и открытие ключей. Просьбы за время идущей проверки сливаются в одну.
//! Предпроверка, которая кончилась без сделки, не будит: у торгуемой монеты их сотни, и Funding читался бы каждую секунду. Покупка, которая не
//! состоялась, будит, только если последний заход её ждал.
//! Кто вызывает: через withdraw_recovery.rs — credit_event.rs (wake), ledger.rs, coin_ride.rs и manual_own/stop_wait.rs (ended),
//! manual_wait.rs и manual_wait_run.rs (freed), engine.rs (resume); pass.rs (awaits). От чего зависит: withdraw_recovery.rs (check), coin_account.rs, venue_ticker.rs. Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use crate::core::coin_key::CoinKey;
use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::types::{BalanceChange, StuckAlert};
use crate::core::{coin_account, venue_ticker};

/// Событие баланса будит сверку и после конца повторов, и после перезапуска. Ордера — нет: продажа человека не должна сама запустить
/// продажу старых монет. Принимает: ядро, событие. Ошибок нет.
pub(in crate::core) fn wake(core: &Core, event: &BalanceChange) {
    if event.venue.0 != "bingx" || event.own {
        return;
    }
    queue_where(core, |a, deal| {
        venue_ticker::ticker_on(core, deal.held_asset(), &a.venue).eq_ignore_ascii_case(&event.asset.ticker)
    });
}

/// Другая сделка той же монеты кончилась (закрыта, остановлена, взята человеком), отпустила монету или её вывод получил хеш: её монеты
/// могли мешать, а события биржи об этом может не быть. Монет у неё не было — только если заход ждал покупку; «Вернуть боту» покупки не
/// имеет, но вложенное есть (как в ledger.rs finish_paused). Принимает: ядро, ID той сделки. Ошибок нет.
pub(in crate::core) fn ended(core: &Core, id: &str) {
    let found = lk(&core.inner.deals).get(id).map(|d| {
        (d.direction.asset.clone(), d.buy.is_some() || !d.invested.is_zero())
    });
    let Some((coin, held)) = found else { return };
    // На бирже остаток один на все сети (решение 416).
    queue_where(core, |a, deal| {
        a.deal_id != id
            && coin_account::key(&a.venue, &coin) == coin_account::key(&a.venue, deal.held_asset())
            && (held || lk(&BUYING).contains(&a.id))
    });
}

/// Ручное действие больше не ждёт монету (выполнено, отменено, отказ): сверка из-за него стояла. Принимает: ядро, ключ монеты. Ошибок нет.
pub(in crate::core) fn freed(core: &Core, key: &CoinKey) {
    queue_where(core, |_, deal| CoinKey::of(deal.held_asset()) == *key);
}

/// Одна проверка каждой открытой сверки: при запуске и когда открыты ключи (до пароля владельца чтение не проходит). Ошибок нет.
pub(in crate::core) fn resume(core: &Core) {
    queue_where(core, |_, _| true);
}

/// Карточки, чей последний заход ждал чужую покупку.
static BUYING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// Запоминает, ждал ли заход чужую покупку. Принимает: id алерта, ждал ли. Ошибок нет.
pub(super) fn awaits(id: &str, purchase: bool) {
    let mut all = lk(&BUYING);
    if purchase {
        all.insert(id.to_string());
    } else {
        all.remove(id);
    }
}

/// Ставит проверку подходящим сверкам. Ошибок нет.
fn queue_where(core: &Core, fits: impl Fn(&StuckAlert, &Deal) -> bool) {
    let ids = lk(&core.inner.alerts)
        .values()
        .filter(|(alert, deal)| alert.balance_recovery.is_some() && fits(alert, deal))
        .map(|(alert, _)| alert.id.clone())
        .collect::<Vec<_>>();
    for id in ids {
        queue_check(core, id);
    }
}

/// Идущие проверки: id алерта → просили ли ещё раз, пока она шла.
static WAKES: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Mutex::default);

/// Проверка отдельной задачей; просьбы за время её работы сливаются в одну. Ошибок нет: рантайма уже нет (выключение) — ничего.
fn queue_check(core: &Core, id: String) {
    use std::collections::hash_map::Entry;
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    match lk(&WAKES).entry(id.clone()) {
        Entry::Occupied(mut entry) => {
            entry.insert(true);
            return;
        }
        Entry::Vacant(entry) => {
            entry.insert(false);
        }
    }
    let core = core.clone();
    tokio::spawn(async move {
        loop {
            let _ = Box::pin(super::check(&core, &id, false)).await;
            let mut wakes = lk(&WAKES);
            if wakes.get(&id) != Some(&true) {
                wakes.remove(&id);
                break;
            }
            wakes.insert(id.clone(), false);
        }
    });
}
