//! Файл: core/manual_own/stop_wait.rs
//! Что делает: решение 621 — выход из шага «Перевод» по нажатию человека. Круг ожидания зачисления выхода не имел: депозит
//! отклонён биржей или не виден — сделка без срока держала место, монету и группу докупки. Теперь перевод дольше
//! transfer.max_time_s — запись экрана «Ручное управление» с кнопкой «Прекратить ожидание» (два подтверждения):
//! 1. запись «перевод не дождались» подтверждена базой (stop_book.rs) — не принята: ожидание продолжается;
//! 2. круг ожидания сам выходит на следующем опросе («исход неизвестен»): сделка остановлена, место, монета и группа свободны,
//!    учёт паузы «запись депозита не разобрана» снят с этого перевода;
//! 3. дальше — кнопки остановленной сделки; монеты придут — stop_late.rs. Денег и монет это нажатие не двигает.
//!
//! Зачисление успело раньше выхода — сделка идёт дальше сама, запись снимается.
//! Кто вызывает: core/transfers.rs (begin, check), transfer_credit.rs (check), cash_transfer.rs (command), cash_transfer/clue.rs
//! (hash), stop_row.rs (WAITS), withdraw_recovery/pass.rs (sent). От чего зависит: stop_book.rs, stop_pause.rs, withdraw_recovery.rs.
//! Настройки: transfer.max_time_s (получатель и монета; не задана — записи на экране нет).

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Utc};

use crate::core::cash_transfer::clue::{Clue, Coins};
use crate::core::cash_transfer::row::venue;
use crate::core::engine::{Core, lk};
use crate::core::op_error::OpError;
use crate::core::types::{DexAccountId, ManualAction, Transfer, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::ErrorCode;
use crate::notify::{acts::end_key, human as hu};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::stop_book::{self, Late};

/// Идущее ожидание зачисления.
#[derive(Clone)]
pub(super) struct Wait {
    pub(super) late: Late,
    pub(super) ticker: String,
    pub(super) since: DateTime<Utc>,
    /// Дольше нормы — запись на экране (stop_row.rs).
    pub(super) shown: bool,
    /// Человек просил прекратить; круг вышел.
    pub(super) stop: bool,
    left: bool,
}

/// Ожидания по сделке (ID сделки один на всю систему).
pub(super) static WAITS: LazyLock<Mutex<HashMap<String, Wait>>> = LazyLock::new(Default::default);

/// Перевод на учёте, пока жив этот страж (ядро, сделка).
pub struct InFlight(Core, String);

impl Drop for InFlight {
    fn drop(&mut self) {
        let Some(w) = lk(&WAITS).remove(&self.1) else { return };
        // Обычный конец перевода — ждать больше нечего. Паника задачи — нет: строка нужна следующему запуску.
        if !w.left && !std::thread::panicking() {
            stop_book::forget(&self.0, &self.1);
        }
        if w.shown {
            crate::core::manual::publish(&self.0);
        }
    }
}

/// Концы перевода ключами «биржа» или «dex/кошелёк». Принимает: ядро, (откуда, куда, счёт DEX). Ошибок нет.
pub(super) fn ends(core: &Core, (from, to, acc): (&VenueId, &VenueId, Option<&DexAccountId>)) -> (String, String) {
    let end = |v: &VenueId| {
        let dex = crate::core::trade_ops::kind(core, v) == Ok(VenueKind::Dex);
        end_key(&v.0, acc.filter(|_| dex).map(|a| a.0.as_str()))
    };
    (end(from), end(to))
}

/// Отправитель принял вывод монеты сделки. Принимает: ядро, сделку, (откуда, куда, счёт DEX), вывод, монеты, начало. Ошибок нет.
pub fn begin(
    core: &Core,
    deal: &str,
    way: (&VenueId, &VenueId, Option<&DexAccountId>),
    t: &Transfer,
    (coin, on_to): Coins<'_>,
    since: DateTime<Utc>,
) -> InFlight {
    let coins = Some(Box::new((coin.clone(), on_to.clone())));
    let clue = Clue { coins, sent: Some(Box::new(t.clone())), ..Clue::default() };
    let late = Late::new(deal, ends(core, way), clue, since);
    // Перезапуск посреди перевода: след уже в базе (621-3). Без ожидания — сделку не держит.
    stop_book::save_nowait(core, &late);
    let w = Wait { late, ticker: coin.ticker.clone(), since, shown: false, stop: false, left: false };
    lk(&WAITS).insert(deal.to_string(), w);
    InFlight(core.clone(), deal.to_string())
}

/// Хеш вывода известен. Не перевод сделки — ничего. Решение 695: первый хеш — монет сделки у отправителя больше нет, сверка другой сделки
/// могла их ждать. Ошибок нет.
pub fn hash(core: &Core, deal: &str, tx: &str) {
    let left = {
        let mut all = lk(&WAITS);
        let Some(w) = all.get_mut(deal) else { return };
        let before = w.late.clue.tx.is_some();
        w.late.clue.tx = Some(tx.to_string()).filter(|x| !x.is_empty());
        stop_book::save_nowait(core, &w.late);
        if w.stop {
            stop_book::watch(w.late.clone());
        }
        !before && w.late.clue.tx.is_some()
    };
    if left {
        crate::core::withdraw_recovery::ended(core, deal);
    }
}

/// Решение 695: сделки, чьих монет у отправителя точно нет, — хеш вывода известен. Приёма заявки мало: монеты ещё могут лежать на счёте.
/// Ошибок нет.
pub(in crate::core) fn sent() -> HashSet<String> {
    lk(&WAITS).iter().filter(|(_, w)| w.late.clue.tx.is_some()).map(|(id, _)| id.clone()).collect()
}

/// Сделки, чей круг ожидания ещё жив. Ошибок нет.
pub(super) fn waiting() -> HashSet<String> {
    lk(&WAITS).keys().cloned().collect()
}

/// Дольше нормы получателя. Ошибок нет: норма не задана — нет.
fn slow(core: &Core, w: &Wait) -> bool {
    let coin = w.late.clue.coins.as_ref().map(|c| crate::core::coin_key::scope_id(&c.0));
    let to = venue(&w.late.to);
    let at = At { venue: Some(&to.0), coin: coin.as_deref() };
    let max = core.inner.deps.settings.integer("transfer.max_time_s", at);
    max.is_ok_and(|m| (Utc::now() - w.since).num_seconds().max(0) as u64 > m)
}

/// Шаг круга ожидания, пока не зачислено: показать запись, если дольше нормы; выйти, если просил человек. Принимает: ядро,
/// сделку. Ошибки: OutcomeUnknown — человек прекратил ожидание (сделка останавливается, повтора и продажи нет).
pub async fn check(core: &Core, deal: &str) -> Result<(), OpError> {
    let w = {
        let mut all = lk(&WAITS);
        let Some(w) = all.get_mut(deal) else { return Ok(()) };
        if !w.stop {
            let show = !w.shown && slow(core, w);
            w.shown |= show;
            drop(all);
            if show {
                crate::core::manual::publish(core);
            }
            return Ok(());
        }
        w.left = true;
        w.clone()
    };
    super::stop_pause::lift(core, &w.late).await;
    let (to, tx) = (hu::venue(&venue(&w.late.to).0), w.late.clue.tx.as_deref().unwrap_or("хеша ещё нет"));
    let text = format!("ожидание перевода на {to} прекращено человеком, монеты могут прийти позже ({tx}) — бот следит и сообщит");
    Err(OpError { code: Some(ErrorCode::OutcomeUnknown), ..OpError::from(text) })
}

/// Команда «Прекратить ожидание». Принимает: ядро, действие, кто. Возвращает: None — действие не отсюда; Some(итог).
pub async fn command(core: &Core, a: &ManualAction, who: &str) -> Option<Result<String, String>> {
    let ManualAction::StopTransferWait { deal_id, sure } = a else {
        return None;
    };
    Some(stop(core, deal_id, *sure, who).await)
}

async fn stop(core: &Core, id: &str, sure: bool, who: &str) -> Result<String, String> {
    let gone = || format!("сделка {id} зачисления уже не ждёт — обновите экран");
    // Отметка — под замком до записи: второе нажатие (Telegram и экран сразу) получит отказ и чужой след не тронет.
    let late = {
        let mut all = lk(&WAITS);
        let w = all.get_mut(id).ok_or_else(gone)?;
        if w.late.stopped {
            return Err(format!("сделка {id}: ожидание уже прекращается"));
        }
        if !sure {
            return Err("нужно второе подтверждение: монеты в пути, бот перестанет их ждать".into());
        }
        w.late.stopped = true;
        w.late.clone()
    };
    let saved = stop_book::save(core, &late).await;
    if !mark(core, id, saved.is_ok()) {
        // Перевод кончился сам, пока писали: строка больше не нужна.
        stop_book::forget(core, id);
        return Err(gone());
    }
    saved.map_err(|e| format!("база не приняла запись: {e} — ожидание продолжается"))?;
    let to = hu::venue(&venue(&late.to).0);
    let text = format!("Сделка {id}: ожидание перевода на {to} прекращается, сделка встанет в «Остановленные»");
    core.inner.deps.log(Level::Warn, "core.transfer_stop", None, format!("{text}; нажал {who}"), None).await;
    Ok(text)
}

/// Итог записи нажатия: принята — круг выходит, монеты ищет stop_late.rs; нет — отметка снята, ждём дальше. Возвращает: нет —
/// ожидания уже нет. Ошибок нет.
fn mark(core: &Core, id: &str, saved: bool) -> bool {
    let mut all = lk(&WAITS);
    let Some(w) = all.get_mut(id) else { return false };
    (w.stop, w.late.stopped) = (saved, saved);
    if saved {
        stop_book::watch(w.late.clone());
    } else {
        stop_book::save_nowait(core, &w.late);
    }
    true
}
