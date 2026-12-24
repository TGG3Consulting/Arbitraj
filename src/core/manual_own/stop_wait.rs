//! Файл: core/manual_own/stop_wait.rs
//! Что делает: решение 621 — выход из шага «Перевод» по нажатию человека. Круг ожидания зачисления выхода не имел: депозит
//! отклонён биржей или не виден — сделка без срока держала место, монету и группу докупки. Теперь перевод дольше
//! transfer.max_time_s — запись экрана «Ручное управление» с кнопкой «Прекратить ожидание» (два подтверждения):
//! 1. запись «перевод не дождались» подтверждена базой (stop_late.rs) — не принята: ожидание продолжается;
//! 2. круг ожидания сам выходит на следующем опросе («исход неизвестен»): сделка остановлена, место, монета и группа свободны,
//!    учёт паузы «запись депозита не разобрана» снят с этого перевода;
//! 3. дальше — кнопки остановленной сделки; монеты придут — stop_late.rs. Денег и монет это нажатие не двигает.
//!
//! Зачисление успело раньше выхода — сделка идёт дальше сама, запись снимается.
//! Кто вызывает: core/transfers.rs (begin, check), transfer_credit.rs (check), cash_transfer.rs (command), cash_transfer/clue.rs
//! (hash), stop_row.rs (WAITS). От чего зависит: stop_late.rs, deposit_unread_open.rs, risk.rs.
//! Настройки: transfer.max_time_s (получатель и монета; не задана — записи на экране нет).

use std::collections::HashMap;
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

use super::stop_late::{self, Late};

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

/// Перевод на учёте, пока жив этот страж.
pub struct InFlight {
    core: Core,
    deal: String,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let Some(w) = lk(&WAITS).remove(&self.deal) else { return };
        // Зачислено или отказано раньше выхода — ждать больше нечего.
        if w.stop && !w.left {
            stop_late::forget(&self.core, &self.deal);
        }
        if w.shown {
            crate::core::manual::publish(&self.core);
        }
    }
}

/// Отправитель принял вывод монеты сделки. Принимает: ядро, сделку, (откуда, куда, счёт DEX), вывод, монеты, начало. Ошибок нет.
pub fn begin(
    core: &Core,
    deal: &str,
    (from, to, acc): (&VenueId, &VenueId, Option<&DexAccountId>),
    t: &Transfer,
    (coin, on_to): Coins<'_>,
    since: DateTime<Utc>,
) -> InFlight {
    let end = |v: &VenueId| {
        let dex = crate::core::trade_ops::kind(core, v) == Ok(VenueKind::Dex);
        end_key(&v.0, acc.filter(|_| dex).map(|a| a.0.as_str()))
    };
    let coins = Some(Box::new((coin.clone(), on_to.clone())));
    let clue = Clue { coins, sent: Some(Box::new(t.clone())), ..Clue::default() };
    let late = Late::new(deal, (end(from), end(to)), clue);
    let w = Wait { late, ticker: coin.ticker.clone(), since, shown: false, stop: false, left: false };
    lk(&WAITS).insert(deal.to_string(), w);
    InFlight { core: core.clone(), deal: deal.to_string() }
}

/// Хеш вывода известен. Не перевод сделки — ничего. Ошибок нет.
pub fn hash(deal: &str, tx: &str) {
    if let Some(w) = lk(&WAITS).get_mut(deal) {
        w.late.clue.tx = Some(tx.to_string()).filter(|x| !x.is_empty());
    }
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
    unpause(core, &w).await;
    let (to, tx) = (hu::venue(&venue(&w.late.to).0), w.late.clue.tx.as_deref().unwrap_or("хеша ещё нет"));
    let text = format!("ожидание перевода на {to} прекращено человеком, монеты могут прийти позже ({tx}) — бот следит и сообщит");
    Err(OpError { code: Some(ErrorCode::OutcomeUnknown), ..OpError::from(text) })
}

/// Перевод больше не держит паузу «запись депозита не разобрана»: последний — пауза снята. Ошибок нет.
async fn unpause(core: &Core, w: &Wait) {
    use crate::core::deposit_unread_open::{Lift, credited};
    let to = venue(&w.late.to);
    let Some(tx) = &w.late.clue.tx else { return };
    let lift = credited(&mut lk(&core.inner.risk), &to, tx);
    if matches!(lift, Lift::Lifted { .. }) {
        crate::core::risk::publish(core);
        let text = format!("{}: ожидание прекращено человеком — пауза {} «запись депозита не разобрана» снята: других таких переводов нет", w.late.deal, to.0);
        core.inner.deps.log(Level::Warn, "core.control", Some(&to.0), text, None).await;
    }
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
    let w = lk(&WAITS).get(id).cloned().ok_or_else(gone)?;
    if w.stop {
        return Err(format!("сделка {id}: ожидание уже прекращается"));
    }
    if !sure {
        return Err("нужно второе подтверждение: монеты в пути, бот перестанет их ждать".into());
    }
    let saved = stop_late::save(core, &w.late).await;
    saved.map_err(|e| format!("база не приняла запись: {e} — ожидание продолжается"))?;
    let asked = lk(&WAITS).get_mut(id).map(|w| w.stop = true).is_some();
    if !asked {
        stop_late::forget(core, id);
        return Err(gone());
    }
    let to = hu::venue(&venue(&w.late.to).0);
    let text = format!("Сделка {id}: ожидание перевода на {to} прекращается, сделка встанет в «Остановленные»");
    core.inner.deps.log(Level::Warn, "core.transfer_stop", None, format!("{text}; нажал {who}"), None).await;
    Ok(text)
}
