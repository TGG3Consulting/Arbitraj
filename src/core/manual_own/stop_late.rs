//! Файл: core/manual_own/stop_late.rs
//! Что делает: решение 621 — монеты сделки, чей перевод перестали ждать: человек нажал «Прекратить ожидание» (stop_wait.rs) или
//! процесс перезапущен посреди перевода. Запись в файле учёта (вид transfer_late) со следом вывода; раз в круг сверки бот
//! спрашивает площадки теми же запросами, что у обычного перевода (cash_transfer/find.rs seek). Денег и монет сам не двигает:
//! - пришли, сделка ещё остановлена — под замком учёта захвачена, зачисление внесено один раз (fills.rs transfer), сделка снова
//!   остановлена на получателе: дальше кнопки человека;
//! - пришли после «Продано вручную» — учёт не меняется, сообщение человеку;
//! - вывод отклонён или откатился, даже если хеш уже был, — монеты на отправителе, сделка остаётся остановленной;
//! - исход самого вывода неизвестен (stop_lost.rs) — так же: вывод ищется по «чем найти» или хешу;
//! - вывод старше глубины истории площадок (clue.rs expired, один срок с возвратами USDT) — вопросов больше нет, одно сообщение;
//!   запись закрытой сделки снята, у остановленной держит кнопки, пока её не закроют;
//! - сделка ещё не остановлена (круг ожидания выходит, закрытие пишется) — запись остаётся до следующего круга.
//!
//! Сами записи — stop_book.rs. Кто вызывает: cash_transfer/find.rs (round, из круга сверки).
//! От чего зависит: stop_book.rs, stop_wait.rs (waiting), cash_transfer/{clue, find}.rs, fills.rs, ledger.rs, transfer_watch.rs.
//! Настроек нет.

use rust_decimal::Decimal;

use crate::core::cash_transfer::clue::{Clue, DEPTH_DAYS, expired};
use crate::core::cash_transfer::find::{Found, Way, end, seek};
use crate::core::cash_transfer::row::venue;
use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::transfer_watch::release_own;
use crate::core::types::{Transfer, TransferStatus, VenueId};
use crate::gateway::errors::ErrorCode;
use crate::notify::human as hu;
use crate::storage::journal::Level;

use super::stop_book::{BOOK, Late, State, forget, save_nowait, state};

/// Круг поиска: каждая запись — своей задачей; прошлый вопрос по ней или круг ожидания ещё идёт — пропуск. Ошибок нет.
pub fn round(core: &Core) {
    let live = super::stop_wait::waiting();
    let mut book = lk(&BOOK);
    for x in book.values_mut().filter(|x| !x.asking && !live.contains(&x.deal)) {
        x.asking = true;
        let (core, x) = (core.clone(), x.clone());
        tokio::spawn(async move {
            Box::pin(ask(&core, &x)).await;
            if let Some(x) = lk(&BOOK).get_mut(&x.deal) {
                x.asking = false;
            }
        });
    }
}

/// Один вопрос площадкам. Ошибок нет: сбой — в следующем круге.
async fn ask(core: &Core, x: &Late) {
    if x.quiet {
        over(core, x);
        return;
    }
    let way = Way { id: &x.deal, from: &x.from, to: &x.to };
    let save = |new: &Clue| {
        if let Some(x) = lk(&BOOK).get_mut(&x.deal) {
            x.clue = new.clone();
            save_nowait(core, x);
        }
    };
    match Box::pin(seek(core, &way, x.clue.clone(), save)).await {
        Ok(Found::Credited(t)) => arrived(core, x, &t).await,
        Ok(Found::Back(why)) => back(core, x, &why).await,
        Ok(Found::NotYet) => unseen(core, x).await,
        Err(e) => {
            let new = lk(&BOOK).get_mut(&x.deal).is_some_and(|x| std::mem::replace(&mut x.said, e.message.clone()) != e.message);
            if new {
                let text = format!("{}: бот ищет монеты перевода, пока нет: {}", x.deal, e.message);
                core.inner.deps.log(Level::Info, "core.transfer_stop", Some(&venue(&x.to).0), text, None).await;
            }
            unseen(core, x).await;
        }
    }
}

/// Прихода нет: биржа могла отменить вывод и после хеша, срок поиска мог выйти. Ошибок нет: сбой — в следующем круге.
async fn unseen(core: &Core, x: &Late) {
    let (Ok(from), Ok(_)) = (end(core, &x.from).await, end(core, &x.to).await) else { return };
    // Без хеша статус уже спросил seek, вывод с кошелька он судит по квитанции.
    if let (Some(_), Some(sent), false) = (&x.clue.tx, &x.clue.sent, x.from.contains('/')) {
        let why = match from.withdrawal_status_for(sent).await {
            Ok(t) if matches!(t.status, TransferStatus::Rejected | TransferStatus::Cancelled) => Some("отправитель отменил вывод".into()),
            Err(e) if e.code == ErrorCode::WithdrawRejected => Some(e.message),
            _ => None,
        };
        if let Some(why) = why {
            return back(core, x, &why).await;
        }
    }
    if expired(x.at) {
        give_up(core, x).await;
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
    let next = if closed { "" } else { "; найдёте и продадите сами — «Продано вручную»" };
    let note = format!("за {DEPTH_DAYS} дней монеты на {} не пришли, бот их больше не ищет: проверьте вывод у {}{tx}{next}", hu::venue(&to.0), hu::venue(&from.0));
    tell(core, &x.deal, &note, &to).await;
}

/// Захват остановленной сделки, чьи монеты числятся в пути на `to`: шаг Selling — кнопки получат отказ. None — другое состояние.
fn claim(core: &Core, id: &str, to: &VenueId) -> Option<Deal> {
    let mut deals = lk(&core.inner.deals);
    let d = deals.get_mut(id).filter(|d| d.step == Step::Halted && d.transit_to.as_ref() == Some(to))?;
    d.step = Step::Selling;
    Some(d.clone())
}

/// Остановлена снова, с причиной; запись и сообщение человеку. Ошибок нет.
async fn halt(core: &Core, mut d: Deal, note: &str, at: &VenueId) {
    d.step = Step::Halted;
    d.note(note);
    crate::core::ledger::save(core, &d).await;
    forget(core, &d.id);
    tell(core, &d.id, note, at).await;
}

async fn tell(core: &Core, deal: &str, note: &str, at: &VenueId) {
    let deps = &core.inner.deps;
    deps.log(Level::Warn, "core.transfer_stop", Some(&at.0), format!("{deal}: {note}"), None).await;
    let tg = hu::Msg::new(hu::WARN, "Монеты перевода остановленной сделки").line(note).id(deal).render();
    deps.notify("deal.transfer_credited", Some(&at.0), &tg).await;
    crate::core::manual::publish(core);
}

/// Захватить не вышло: запись снимается, если перевод за сделкой кончен, иначе ждёт следующего круга (621-1). Возвращает: да —
/// сделка закрыта, человеку надо сказать. Ошибок нет.
fn over(core: &Core, x: &Late) -> bool {
    let state = state(core, x);
    if matches!(state, State::Settled | State::Closed) {
        forget(core, &x.deal);
    }
    state == State::Closed
}

/// Монеты пришли (см. шапку). Ошибок нет.
async fn arrived(core: &Core, x: &Late, t: &Transfer) {
    let to = venue(&x.to);
    let place = hu::venue(&to.0);
    let Some(mut d) = claim(core, &x.deal, &to) else {
        if !over(core, x) {
            return;
        }
        release_own(core, &t.asset, &to, &x.deal, "перевод дошёл").await;
        let note = format!("{} {} пришли на {place}, а сделка уже закрыта: в её учёт они не входят, бот их не трогает — если вы их ещё не продали, они ваши", t.amount, t.asset.ticker);
        return tell(core, &x.deal, &note, &to).await;
    };
    release_own(core, &t.asset, &to, &x.deal, "перевод дошёл").await;
    // Вывод с хешем — как у обычного перевода; ответ на вывод потерян — запись только о приходе.
    let clue = lk(&BOOK).get(&x.deal).map_or_else(|| x.clue.clone(), |x| x.clue.clone());
    let mut sent = clue.sent.map_or_else(|| t.clone(), |s| *s);
    sent.tx_hash = clue.tx.or(sent.tx_hash);
    let price = d.buy.as_ref().map_or(Decimal::ZERO, |b| b.avg_price);
    if d.relay_route.take().is_some() && t.asset != *d.held_asset() {
        d.position_asset = Some(Box::new(t.asset.clone()));
    }
    Box::pin(crate::core::fills::transfer(core, &mut d, &sent, t, &to, price)).await;
    let note = format!("{} {} пришли на {place}, сделка остановлена — продайте кнопкой: сам бот их не продаёт и не переводит", t.amount, t.asset.ticker);
    halt(core, d, &note, &to).await;
}

/// Вывод отклонён или откатился: монеты на отправителе, карантин этого перевода снят. Ошибок нет.
async fn back(core: &Core, x: &Late, why: &str) {
    let from = venue(&x.from);
    let claimed = claim(core, &x.deal, &venue(&x.to));
    if claimed.is_none() && !over(core, x) {
        return;
    }
    let mut note = format!("перевода не было ({why}): монеты на {}", hu::venue(&from.0));
    if let Some(coins) = &x.clue.coins
        && release_own(core, &coins.0, &from, &x.deal, "вывода не было, монеты на месте").await
    {
        note.push_str("; карантин монеты снят");
    }
    match claimed {
        Some(mut d) => {
            (d.transit_to, d.relay_route) = (None, None);
            halt(core, d, &note, &from).await;
        }
        None => tell(core, &x.deal, &note, &from).await,
    }
}
