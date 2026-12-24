//! Файл: core/manual_own/stop_late.rs
//! Что делает: решение 621 — монеты сделки, чей перевод человек перестал ждать (stop_wait.rs). Запись «перевод не дождались» в
//! файле учёта (вид transfer_late) со следом вывода; раз в круг сверки бот спрашивает площадки теми же запросами, что у
//! обычного перевода (cash_transfer/find.rs seek). Денег и монет сам не двигает:
//! - пришли, сделка ещё остановлена — под замком учёта захвачена, зачисление внесено один раз (fills.rs transfer), сделка снова
//!   остановлена на получателе: дальше кнопки человека;
//! - пришли после «Продано вручную» — учёт не меняется, сообщение человеку;
//! - вывод отклонён или откатился — монеты на отправителе, сделка остаётся остановленной.
//!
//! Пока запись есть: «Продать сейчас» и «Продать и перегнать» отказывают (монеты в пути), «Продано вручную» считает деньги
//! полученными на получателе и сама их не везёт — кнопка «Перегнать».
//! Кто вызывает: stop_wait.rs, sold.rs, manual_halted.rs, manual_feed.rs, cash_transfer/{find, record}.rs (round, load).
//! От чего зависит: cash_transfer/{clue, find}.rs, fills.rs, ledger.rs, transfer_watch.rs, persist.rs. Настроек нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::cash_transfer::clue::Clue;
use crate::core::cash_transfer::find::{Found, Way, seek};
use crate::core::cash_transfer::row::venue;
use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::persist;
use crate::core::types::{Transfer, VenueId};
use crate::notify::human as hu;
use crate::storage::journal::Level;

/// Вид записи в core_state.
pub const KIND: &str = "transfer_late";

/// Перевод сделки, которого перестали ждать.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Late {
    pub deal: String,
    /// Концы: «биржа» или «dex/кошелёк».
    pub from: String,
    pub to: String,
    pub clue: Clue,
    /// Идёт запрос площадкам; последний ответ «пока нет» — в журнал только новый.
    #[serde(skip)]
    asking: bool,
    #[serde(skip)]
    said: String,
}

impl Late {
    pub fn new(deal: &str, (from, to): (String, String), clue: Clue) -> Self {
        Late { deal: deal.into(), from, to, clue, asking: false, said: String::new() }
    }
}

/// Записи по сделке (ID сделки один на всю систему).
static BOOK: LazyLock<Mutex<HashMap<String, Late>>> = LazyLock::new(Default::default);

/// Записывает в базу, потом в память. Ошибки: база не приняла.
pub async fn save(core: &Core, x: &Late) -> Result<(), String> {
    persist::save(&core.inner.deps.db, KIND, &x.deal, x).await.map_err(|e| e.to_string())?;
    lk(&BOOK).insert(x.deal.clone(), x.clone());
    Ok(())
}

/// Записи больше нет. Ошибок нет.
pub fn forget(core: &Core, deal: &str) {
    if lk(&BOOK).remove(deal).is_some() {
        persist::remove_nowait(&core.inner.deps.db, KIND, deal);
    }
}

/// При запуске. Ошибок нет (сбой чтения — журнал).
pub async fn load(core: &Core) {
    match persist::load::<Late>(&core.inner.deps.db, KIND).await {
        Ok(rows) => lk(&BOOK).extend(rows.into_iter().map(|x| (x.deal.clone(), x))),
        Err(e) => {
            let text = format!("Записи «перевод не дождались» не прочитаны: {e}");
            core.inner.deps.log(Level::Error, "core.transfer_stop", None, text, None).await;
        }
    }
}

/// Где монеты сделки ждут: получатель перевода, которого не дождались. None — такой записи нет. Ошибок нет.
pub fn place(deal: &str) -> Option<VenueId> {
    lk(&BOOK).get(deal).map(|x| venue(&x.to))
}

/// Почему бот не продаст: монеты ещё в пути. None — можно. Ошибок нет.
pub fn blocked(deal: &str) -> Option<String> {
    let to = hu::venue(&place(deal)?.0);
    Some(format!("монеты ещё в пути на {to}: придут — бот сообщит, и кнопка заработает; продали сами — «Продано вручную»"))
}

/// Круг поиска: каждая запись — своей задачей; прошлый вопрос по ней ещё идёт — пропуск. Ошибок нет.
pub fn round(core: &Core) {
    let mut book = lk(&BOOK);
    for x in book.values_mut().filter(|x| !x.asking) {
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
    let way = Way { id: &x.deal, from: &x.from, to: &x.to };
    let save = |new: &Clue| {
        if let Some(x) = lk(&BOOK).get_mut(&x.deal) {
            x.clue = new.clone();
            persist::save_nowait(&core.inner.deps.db, KIND, &x.deal, x);
        }
    };
    match Box::pin(seek(core, &way, x.clue.clone(), save)).await {
        Ok(Found::Credited(t)) => arrived(core, x, &t).await,
        Ok(Found::Back(why)) => back(core, x, &why).await,
        Ok(Found::NotYet) => {}
        Err(e) => {
            let new = lk(&BOOK).get_mut(&x.deal).is_some_and(|x| std::mem::replace(&mut x.said, e.message.clone()) != e.message);
            if new {
                let text = format!("{}: бот ищет монеты перевода, пока нет: {}", x.deal, e.message);
                core.inner.deps.log(Level::Info, "core.transfer_stop", Some(&venue(&x.to).0), text, None).await;
            }
        }
    }
}

/// Захват остановленной сделки, чьи монеты числятся в пути на `to`: шаг Selling — кнопки получат отказ. None — сделку закрыл
/// человек, или монеты уже внесены. Ошибок нет.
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
    let tg = hu::Msg::new(hu::WARN, "Монеты перевода, которого перестали ждать").line(note).id(deal).render();
    deps.notify("deal.transfer_credited", Some(&at.0), &tg).await;
    crate::core::manual::publish(core);
}

/// Монеты пришли (см. шапку). Ошибок нет.
async fn arrived(core: &Core, x: &Late, t: &Transfer) {
    let to = venue(&x.to);
    let place = hu::venue(&to.0);
    crate::core::transfer_watch::release(core, &t.asset, &to, &x.deal).await;
    let Some(mut d) = claim(core, &x.deal, &to) else {
        forget(core, &x.deal);
        // Внесено до падения процесса, а запись осталась: говорить не о чем.
        if lk(&core.inner.deals).get(&x.deal).is_some_and(|d| d.step == Step::Halted) {
            return;
        }
        let note = format!("{} {} пришли на {place}, а сделка уже закрыта: в её учёт они не входят, бот их не трогает — если вы их ещё не продали, они ваши", t.amount, t.asset.ticker);
        return tell(core, &x.deal, &note, &to).await;
    };
    // Вывод с хешем — как у обычного перевода; ответ на вывод потерян — запись только о приходе.
    let clue = lk(&BOOK).get(&x.deal).map_or_else(|| x.clue.clone(), |x| x.clue.clone());
    let mut sent = clue.sent.map_or_else(|| t.clone(), |s| *s);
    sent.tx_hash = clue.tx.or(sent.tx_hash);
    let price = d.buy.as_ref().map_or(Decimal::ZERO, |b| b.avg_price);
    if d.relay_route.take().is_some() && t.asset != *d.held_asset() {
        d.position_asset = Some(Box::new(t.asset.clone()));
    }
    Box::pin(crate::core::fills::transfer(core, &mut d, &sent, t, &to, price)).await;
    let note = format!("{} {} пришли на {place} после остановки ожидания — продайте кнопкой: сам бот их не продаёт и не переводит", t.amount, t.asset.ticker);
    halt(core, d, &note, &to).await;
}

/// Вывод отклонён или откатился: монеты на отправителе. Ошибок нет.
async fn back(core: &Core, x: &Late, why: &str) {
    let from = venue(&x.from);
    let note = format!("перевода не было ({why}): монеты на {}", hu::venue(&from.0));
    match claim(core, &x.deal, &venue(&x.to)) {
        Some(mut d) => {
            (d.transit_to, d.relay_route) = (None, None);
            halt(core, d, &note, &from).await;
        }
        None => {
            forget(core, &x.deal);
            tell(core, &x.deal, &note, &from).await;
        }
    }
}
