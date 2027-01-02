//! Файл: core/cash_swap/hand.rs
//! Что делает: решение 770, П7.3, часть 3 — кнопки обмена выручки, чей исход бот не узнал: запись «Ручного управления» и команда ManualAction::CashSwap.
//! «Обмена не было — обменять»: бот сам проверяет прежний ордер (proof.rs). Его не было — обмен идёт заново, а прежний ордер остаётся в списке (DealCash.priors), и бот ищет его дальше: найдётся —
//! скажет, учёт не меняет (again.rs). Доказать нечем — в записи появляется вторая кнопка, «Проверено: обмена не было», с тем, что бот увидел; её команда несёт хеши, которые человек видел.
//! Отказ — с причиной, запись на месте. Команда несёт метку состояния: оно сменилось, пока человек решал, — отказ.
//! Кто вызывает: commands.rs (command), manual_cash.rs (record). От чего зависит: proof.rs, run.rs, send.rs, again.rs, cash_return_claim.rs, cash_return_parts.rs. Память о второй кнопке — в процессе
//! (wake.rs Swaps). Настроек нет.

use rust_decimal::Decimal;

use crate::core::cash_return_claim;
use crate::core::cash_return_parts as parts;
use crate::core::cash_return_state::{Change, Prior, Swap, UsdtReturn};
use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::types::{ManualAction, ManualButton, ManualRecord, RecordKind};
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::proof::{Proof, look};
use super::run::{Key, LOG, client, read, start};

/// Что бот увидел и чего доказать не смог: вторая кнопка записи.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Told {
    mark: String,
    why: String,
    seen: Vec<String>,
}

/// Что за обмен видел человек: валюты, до или после вывода, номер ордера и когда он записан. Ошибок нет.
fn mark(c: &Change) -> String {
    let sent = if let Swap::Sent { at, .. } = &c.step { at.timestamp_millis() } else { 0 };
    format!("{}>{}.{}.{}.{sent}", c.give, c.take, u8::from(c.after), c.n)
}

/// Сколько отдавал отправленный ордер кошелька: меньше остатка, если денег было меньше. Ордер не отправлен — остаток. Ошибок нет.
fn sent_sum(c: &Change) -> Decimal {
    if let Swap::Sent { req, .. } = &c.step { req.qty } else { c.left() }
}

/// Исход обмена ищут, и бот уже позвал человека. Ошибок нет.
fn asks(c: &Change) -> Option<&str> {
    if let Swap::Sent { ask: Some(why), .. } = &c.step { Some(why) } else { None }
}

/// Записи обо всех таких обменах. Ошибок нет.
pub(in crate::core) fn records(core: &Core) -> Vec<ManualRecord> {
    let mine = |d: &&Deal| parts::all(d).iter().any(|p| p.swap().is_some_and(|c| asks(&c).is_some()));
    let all: Vec<Deal> = lk(&core.inner.deals).values().filter(mine).cloned().collect();
    all.iter().flat_map(|d| parts::all(d).into_iter().filter_map(|p| record(core, d, p))).collect()
}

/// Запись «Ручного управления» об обмене части. None — человек не нужен. Ошибок нет.
fn record(core: &Core, d: &Deal, part: &UsdtReturn) -> Option<ManualRecord> {
    let c = part.swap()?;
    let why = asks(&c)?.to_string();
    let (key, v) = (parts::key(d, c.spot()), h::venue(&c.at.0));
    let (mark, what) = (mark(&c), format!("{} → {}", h::amount(c.left(), &c.give), c.take));
    let id = client(&c.step).unwrap_or_default();
    let action = |seen| ManualAction::CashSwap { deal_id: key.clone(), mark: mark.clone(), seen };
    let button = |code: &str, title: &str, action, confirm, quiet| ManualButton { code: code.into(), title: title.into(), action, confirm, input: None, disabled: None, quiet, second: None };
    let first = format!("Обменять {what} на {v} заново? Бот сначала сам проверит, что прежнего обмена не было; если это не доказать — ответит почему, и обмена не будет.");
    let mut buttons = vec![button("swap_no", "Обмена не было — обменять", action(None), first, false)];
    let told = core.inner.swaps.told(&(d.id.clone(), c.spot())).filter(|x| x.mark == mark);
    if let Some(x) = &told {
        let ask = format!("Обменять {what} на {v} заново? {}. Если это и был обмен, деньги поменяются второй раз — из чужих. Вы проверили, что обмена не было?", x.why);
        buttons.push(button("swap_sure", "Проверено: обмена не было", action(Some(x.seen.clone())), ask, true));
    }
    let more = told.map_or(String::new(), |x| format!("; бот проверил: {}", x.why));
    let full = format!("{why}{more}");
    Some(ManualRecord {
        key: ManualRecord::key_of(RecordKind::CashSwap, &key),
        kind: RecordKind::CashSwap,
        object_id: key,
        deal_id: d.id.clone(),
        venue: c.at.0.clone(),
        text: h::Msg::new(h::WARN, RecordKind::CashSwap.title())
            .line(format!("{what} на {v}"))
            .kv("Ордер", id)
            .reason(&full)
            .todo("проверить на площадке, исполнился ли этот ордер; не было — «Обмена не было — обменять»")
            .id(&d.id)
            .render(),
        reason: crate::notify::reason::short(&full),
        reason_full: full,
        holders: vec![],
        buttons,
    })
}

/// Команда записи. None — она не отсюда. Ошибки: обмена не будет; почему.
pub(in crate::core) async fn command(core: &Core, a: &ManualAction, who: &str) -> Option<Result<String, String>> {
    let ManualAction::CashSwap { deal_id, mark, seen } = a else { return None };
    Some(Box::pin(press(core, deal_id, mark, seen.as_deref(), who)).await)
}

/// Меняет обмен, только если он ровно такой, каким его проверяли: номер ордера или «чем найти» могли узнать, пока шла проверка. Возвращает: None — уже другой; Some(ошибка базы). Ошибок нет.
async fn swap(core: &Core, key: &Key, was: &Change, f: impl FnOnce(&mut Deal, &mut Change)) -> Option<Option<String>> {
    {
        let mut deals = lk(&core.inner.deals);
        let d = deals.get_mut(&key.deal)?;
        let mut c = parts::part(d, &key.spot)?.swap().filter(|c| c == was)?;
        f(d, &mut c);
        parts::put(d, c.into());
    }
    Some(crate::core::ledger::save_now(core, &key.deal).await)
}

async fn press(core: &Core, id: &str, was: &str, sure: Option<&[String]>, who: &str) -> Result<String, String> {
    const MOVED: &str = "Состояние обмена изменилось, пока вы решали, — обновите экран. Обмен не начат.";
    let (deal, spot) = parts::parse(id);
    let spot = {
        let deals = lk(&core.inner.deals);
        let d = deals.get(deal).ok_or(format!("сделки {deal} нет в учёте"))?;
        parts::by_key(d, spot.as_ref()).ok_or(MOVED)?.spot()
    };
    let key = Key { deal: deal.to_string(), spot };
    // Вторая кнопка той же части, пока идёт эта, — отказ.
    let _claim = cash_return_claim::claim(deal, &key.spot)?;
    let c = read(core, &key).filter(|c| mark(c) == was && asks(c).is_some()).ok_or(MOVED)?;
    let place = (key.deal.clone(), key.spot.clone());
    // «Проверено» — только о том, что бот показал сам: иначе это первый вопрос.
    let told = core.inner.swaps.told(&place).filter(|x| x.mark == was);
    let sure = sure.filter(|seen| told.is_some_and(|x| x.seen == *seen));
    let (same_id, checked) = match look(core, &key, &c, sure.unwrap_or_default()).await {
        Proof::Never { same_id } => (same_id, false),
        Proof::There { id, other } => {
            core.inner.swaps.forget(&place);
            if other {
                return Err(format!("Обмен не начат: прежний обмен вошёл другой транзакцией — {id}: отправил её тот же кошелёк с тем же nonce, и ушла ровно сумма ордера — {}. Деньги уже ушли, менять заново нечего; итог по новому хешу бот сам не узнает.", h::amount(sent_sum(&c), &c.give)));
            }
            // Поиск мог кончиться: «автоматически не найти».
            start(core, &key.deal, &key.spot);
            return Err(format!("Обмен не начат: прежний ордер есть — {id}. Бот дождётся его итога сам."));
        }
        Proof::Later(why) => return Err(format!("Обмен не начат: {why}.")),
        // Доказать нечем, и человек именно это уже видел.
        Proof::Ask { seen, .. } if sure.is_some() && seen.is_empty() => (false, true),
        Proof::Ask { why, seen } => {
            core.inner.swaps.tell(place, Told { mark: was.to_string(), why: why.clone(), seen });
            return Err(format!("Обмен не начат: сам бот не доказал, что его не было, — {why}. Проверьте на площадке. Не было — нажмите «Проверено: обмена не было»."));
        }
    };
    let text = format!("Обмен {} на {}: прежнего ордера {} не было ({who}) — меняем заново", h::amount(c.left(), &c.give), h::venue(&c.at.0), client(&c.step).unwrap_or_default());
    let prior = Prior {
        from: key.spot.at.clone(),
        no: key.spot.no,
        at: c.at.clone(),
        give: c.give.clone(),
        take: c.take.clone(),
        n: c.n,
        given: c.given,
        sent: c.step.clone(),
        seen: sure.unwrap_or_default().to_vec(),
        sure: checked,
        same_id,
        by: who.to_string(),
    };
    let done = swap(core, &key, &c, |d, x| {
        d.note(text.clone());
        if let Some(cash) = d.cash.as_mut() {
            cash.priors.push(prior);
        }
        x.step = Swap::Ready { why: None };
    });
    let refused = done.await.ok_or(MOVED)?;
    core.inner.swaps.forget(&place);
    super::send::idle(core, &c);
    core.inner.deps.log(Level::Info, LOG, Some(&c.at.0), format!("Сделка {deal}: {text}"), None).await;
    start(core, &key.deal, &key.spot);
    // Без записи в базу нового ордера не будет: его ID пишется той же сделкой, вместе с прежним ордером (send.rs record).
    let tail = refused.map_or(String::new(), |e| format!("; база пока не приняла запись: {e} — ордера не будет, пока не примет"));
    Ok(format!("Сделка {deal}: {text}{tail}"))
}

/// Прежний ордер, вместо которого ставят нынешний: человек сказал «его не было», и с тех пор ничего не отдано. Ошибок нет.
pub(super) fn prior(core: &Core, key: &Key, c: &Change) -> Option<Prior> {
    let deals = lk(&core.inner.deals);
    let all = &deals.get(&key.deal)?.cash.as_ref()?.priors;
    all.iter().rev().find(|x| x.spot() == key.spot && x.at == c.at && x.give == c.give && x.n <= c.n && x.given == c.given).cloned()
}

/// ID для следующего ордера биржи: прежний, если повтор она отклонит сама. Только первому ордеру после ответа человека. Ошибок нет.
pub(super) fn same_id(core: &Core, key: &Key, c: &Change) -> Option<String> {
    let x = prior(core, key, c).filter(|x| x.same_id && x.n == c.n)?;
    client(&x.sent).map(str::to_string)
}

/// Прежний ордер всё-таки есть или его снова не исключить, а нового ещё нет: обмен снова ждёт его. Принимает: ядро, часть, прежний ордер, почему. Возвращает: нет — новый уже отправлен, обмен закончен или
/// часть другая. Ошибок нет.
pub(super) async fn back(core: &Core, key: &Key, x: &Prior, why: &str) -> bool {
    let Some(c) = read(core, key).filter(|c| client(&c.step).is_none() && prior(core, key, c).as_ref() == Some(x)) else { return false };
    let mut step = x.sent.clone();
    if let Swap::Sent { ask, .. } = &mut step {
        *ask = Some(why.to_string());
    }
    let done = swap(core, key, &c, |d, now| {
        d.note(format!("Обмен на {}: {why} — нового ордера не будет, снова ждём прежний", h::venue(&x.at.0)));
        if let Some(cash) = d.cash.as_mut() {
            cash.priors.retain(|p| p != x);
        }
        now.step = step;
    });
    if done.await.is_none() {
        return false;
    }
    super::send::idle(core, &c);
    start(core, &key.deal, &key.spot);
    true
}
