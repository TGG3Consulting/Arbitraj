//! Файл: core/manual_own/stop_end.rs
//! Что делает: решение 621 — площадка ответила, что монет остановленной сделки нет:
//! - хеш уже был, а биржа вывод отменила — статус вывода у отправителя; окончательный отказ — монеты на отправителе;
//! - вывод старше глубины истории площадок (clue.rs expired, один срок с возвратами USDT) — вопросов больше нет, одно сообщение;
//!   запись закрытой сделки снята, у остановленной держит кнопки, пока её не закроют.
//!
//! Сбой связи, запертые секреты, неподключённая площадка — не ответ (says_no): ни отправителя не спрашиваем, ни поиск не кончаем.
//! Кто вызывает: stop_late.rs (ask). От чего зависит: stop_book.rs, stop_late.rs (back, tell), cash_transfer/{clue, find}.rs.
//! Настроек нет.

use crate::core::cash_transfer::clue::{DEPTH_DAYS, expired};
use crate::core::cash_transfer::find::end;
use crate::core::cash_transfer::row::venue;
use crate::core::engine::{Core, lk};
use crate::core::types::{Transfer, TransferStatus};
use crate::gateway::errors::ErrorCode;
use crate::notify::human as hu;

use super::stop_book::{BOOK, Late, State, forget, save_nowait, state};
use super::stop_late::{back, tell};

/// Ответила ли площадка «нет». Принимает: известен ли хеш (тогда отвечал получатель, иначе отправитель), код ошибки вопроса
/// (None — ответ без ошибки). Без хеша «вывода нет в истории» адаптеры отдают как BadResponse, а «искать не умею» —
/// NotApplicable: другого ответа не будет. Ошибок нет.
pub fn says_no(hash: bool, failed: Option<ErrorCode>) -> bool {
    match failed {
        None | Some(ErrorCode::DepositNotCredited) => true,
        Some(ErrorCode::BadResponse | ErrorCode::NotApplicable) => !hash,
        Some(_) => false,
    }
}

/// Прихода в этом круге нет. Принимает: ядро, запись, код ошибки вопроса. Ошибок нет: сбой — в следующем круге.
pub(super) async fn unseen(core: &Core, x: &Late, failed: Option<ErrorCode>) {
    if !says_no(x.clue.tx.is_some(), failed) {
        return;
    }
    if let Some(why) = Box::pin(refused(core, x)).await {
        return back(core, x, &why).await;
    }
    if expired(x.at) {
        give_up(core, x).await;
    }
}

/// Отменил ли отправитель вывод, чей хеш уже был. Без хеша статус уже спросил seek, вывод с кошелька он судит по квитанции.
/// Возвращает: причину; None — не отменял или не ответил. Ошибок нет.
async fn refused(core: &Core, x: &Late) -> Option<String> {
    let sent = x.clue.sent.as_deref().filter(|_| x.clue.tx.is_some() && !x.from.contains('/'))?;
    // Хеш уже известен — адаптер судит о статусе с ним (Poloniex «COMPLETE ERROR»).
    let sent = Transfer { tx_hash: x.clue.tx.clone(), ..sent.clone() };
    match end(core, &x.from).await.ok()?.withdrawal_status_for(&sent).await {
        Ok(t) if matches!(t.status, TransferStatus::Rejected | TransferStatus::Cancelled) => Some("отправитель отменил вывод".into()),
        Err(e) if e.code == ErrorCode::WithdrawRejected => Some(e.message),
        _ => None,
    }
}

/// Срок поиска вышел (см. шапку): одно сообщение. Ошибок нет.
async fn give_up(core: &Core, x: &Late) {
    let closed = match state(core, x) {
        State::Other => return,
        State::Settled => return forget(core, &x.deal),
        State::Closed => true,
        State::InTransit => false,
    };
    if closed {
        forget(core, &x.deal);
    } else if let Some(x) = lk(&BOOK).get_mut(&x.deal) {
        x.quiet = true;
        save_nowait(core, x);
    }
    let (from, to) = (venue(&x.from), venue(&x.to));
    let tx = x.clue.tx.as_deref().map_or_else(String::new, |t| format!(", хеш {t}"));
    let next = if closed { String::new() } else { format!("; {BY_HAND}") };
    let note = format!("за {DEPTH_DAYS} дней монеты на {} не пришли, бот их больше не ищет: проверьте вывод у {}{tx}{next}", hu::venue(&to.0), hu::venue(&from.0));
    tell(core, &x.deal, &note, &to).await;
}

/// Что делать человеку, когда бот больше не ищет.
pub(super) const BY_HAND: &str = "нашли и продали — «Продано вручную» с вашей суммой, не нашли — «Продано вручную» с суммой 0";
