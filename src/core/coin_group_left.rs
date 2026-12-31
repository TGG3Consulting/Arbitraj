//! Файл: core/coin_group_left.rs
//! Что делает: решение 394 (ревью 3 t179; записка 269, п. 13) — сделка группы докупки, ушедшая с пути (застряла, ждёт
//! человека, остановлена, передана человеку), сразу помечается «была частью группы» (DealGroup.left) со строкой в
//! хронологию: дальше она отдельная сделка, её возврат USDT — свой (coin_group::hold_parts), общий возврат её не ждёт
//! (coin_group::running). Было: пометка появлялась только при закрытии не обычной продажей или после общего возврата.
//! Пометка не снимается: исполнитель и ручные действия сохраняют свою копию сделки (без пометки) — при сохранении
//! пометка из учёта переносится в сохраняемую запись (ledger::save).
//! unsent — после перезапуска: выручка сделки группы, которой нет ни в чьём возврате (решения 394, 587).
//! Кто вызывает: ledger.rs (save, только у сделок с группой), cash_return_deal.rs (prepare → sync перед hold_parts),
//! ledger_now.rs (mark, keep), ledger_load.rs (unsent).
//! От чего зависит: deal.rs, engine.rs (учёт сделок).
//! Настройки: нет.

use std::collections::{HashMap, HashSet};

use rust_decimal::Decimal;

use crate::core::types::VenueId;

use super::deal::{Deal, Step};
use super::cash_return_state::CHECK;
use super::engine::{Core, lk};

/// Шаг вне пути сделки группы (п. 13). Ошибок нет.
fn off_path(s: Step) -> bool {
    matches!(
        s,
        Step::Stuck | Step::WaitingHuman | Step::Halted | Step::TakenOver
    )
}

/// Что делает: пометка «была частью группы» для сохраняемой сделки группы: шаг вне пути — пометить (строка в
/// хронологию); в учёте уже помечена — перенести пометку. Принимает: ядро, сохраняемую сделку. Возвращает: копию с
/// пометкой (сохранить её) или None — без изменений (нет группы, уже помечена, на пути). Ошибок нет.
pub fn mark(core: &Core, deal: &Deal) -> Option<Box<Deal>> {
    let group = deal.group.as_ref()?;
    let id = &group.id;
    let ledger = lk(&core.inner.deals);
    let stored = ledger
        .get(&deal.id)
        .filter(|d| d.group.as_ref().is_some_and(|g| g.left));
    let was = stored.is_some() || group.left;
    if !was && !off_path(deal.step) {
        return None;
    }
    let prefix = format!("Была частью группы докупки {id}:");
    let prior = stored
        .and_then(|d| {
            d.timeline
                .iter()
                .find(|(_, text)| text.starts_with(&prefix))
        })
        .cloned();
    drop(ledger);
    if group.left
        && prior
            .as_ref()
            .is_none_or(|note| deal.timeline.contains(note))
    {
        return None;
    }
    let mut out = Box::new(deal.clone());
    if let Some(y) = out.group.as_mut() {
        y.left = true;
    }
    if let Some(note) = prior {
        if !out.timeline.contains(&note) {
            let i = out.timeline.partition_point(|(at, _)| *at <= note.0);
            out.timeline.insert(i, note);
        }
    } else if !was {
        out.note(format!(
            "{prefix} сделка ушла с пути ({}) — дальше отдельной сделкой, свой возврат USDT (п. 13, решение 394)",
            super::deal_text::step_name(deal.step)
        ));
    }
    Some(out)
}

/// Что делает: пометка mark — в саму запись учёта (под её замком, ledger_now.rs save_now): признак и недостающие строки
/// хронологии; прочие поля записи не трогаются. Принимает: запись учёта, помеченную копию. Ошибок нет.
pub(super) fn keep(d: &mut Deal, marked: &Deal) {
    if let Some(g) = d.group.as_mut() {
        g.left = true;
    }
    for n in &marked.timeline {
        if !d.timeline.contains(n) {
            let i = d.timeline.partition_point(|(at, _)| *at <= n.0);
            d.timeline.insert(i, n.clone());
        }
    }
}

/// Что делает: ревью 4 t179, Н7 — пометка «была частью группы» из ЗАПИСИ УЧЁТА в копию сделки перед решением о
/// возврате (шаг возврата при закрытии: prepare в cash_return_deal.rs → coin_group::hold_parts): путь «застряла →
/// режим застрявшей монеты продал на площадке плана без перегона» закрывается копией задачи без пометки — без этого
/// её выручка ушла бы в общий возврат группы, а Telegram писал бы «свой возврат». Принимает: ядро, сделку (копию
/// вызывающего). Ошибок нет.
pub fn sync(core: &Core, deal: &mut Deal) {
    if deal.group.as_ref().is_none_or(|g| g.left) {
        return;
    }
    let was = recorded(core, deal);
    if was && let Some(g) = deal.group.as_mut() {
        g.left = true;
    }
}

pub(super) fn recorded(core: &Core, deal: &Deal) -> bool {
    lk(&core.inner.deals)
        .get(&deal.id)
        .is_some_and(|d| d.group.as_ref().is_some_and(|g| g.left))
}

/// Валюта, в которой ждёт выручка сделки группы: подписанная, а без подписи — основная валюта площадки из снимка сделки. Снимка нет — «USDT», как раньше. Ошибок нет.
pub(super) fn waits_in(d: &Deal) -> String {
    let signed = d.group.as_ref().and_then(|g| g.cur.as_deref());
    let main = || d.cash.as_ref()?.name(&d.direction.sell_on, &crate::core::types::Cash::Base).ok();
    signed.or_else(main).unwrap_or("USDT").to_string()
}

/// Выручка закрытой сделки группы докупки, которой после перезапуска нет ни в чьём возврате, — «не вернулись» со страховкой,
/// решает человек; сам бот ничего не переводит:
/// - ждала общего возврата (wait, только в памяти) — перезапуск его потерял (решение 394);
/// - записана «в общем возврате сделки B», а в записанной B её нет: B не записалась в базу, и процесс упал (решение 587).
///
/// Сумма группы у B включает сделку — деньги числит B, не трогаем; самой B в базе нет — судить не по чему, строка в лог.
/// Общий возврат группы начинался, но не записан (`started`) — перевод мог уйти: у каждой её сделки просьба проверить; решение 770 — у сделок с той же валютой
/// выручки: в другой валюте возврат был бы другим переводом.
/// Принимает: ядро, сделку, «ID → носитель» по суммам групп, все загруженные ID, группы (и валюта выручки) с незаписанным возвратом.
/// Возвращает: площадку, сумму, причину, мог ли перевод уйти.
pub(super) fn unsent(
    core: &Core,
    d: &Deal,
    shared: &HashMap<String, String>,
    known: &HashSet<String>,
    started: &HashSet<(String, String)>,
) -> Option<(VenueId, Decimal, String, bool)> {
    let g = d.group.as_ref()?;
    if let Some((from, amount)) = g.wait.clone() {
        let began = started.contains(&(g.id.clone(), waits_in(d)));
        let why = if began {
            format!("перезапуск: общий возврат группы начинался, но в базу не записался — {CHECK} (решение 587)")
        } else {
            format!("перезапуск: общий возврат {} группы докупки не состоялся (решение 394)", waits_in(d))
        };
        return Some((from, amount, why, began));
    }
    let b = g.shared_in.as_ref().filter(|_| d.step == Step::Closed && !shared.contains_key(&d.id))?;
    if !known.contains(b) {
        tracing::warn!(deal = %d.id, bearer = %b, "носителя общего возврата группы нет в учёте — возврат сделки не проверить");
        return None;
    }
    let amount = super::cash_return_deal::amount_of(core, d, &d.at);
    let why = format!(
        "перезапуск: общий возврат группы в сделке {b} в базу не записался, выручки этой сделки в нём нет — {CHECK} (решение 587)"
    );
    (amount > Decimal::ZERO).then(|| (d.at.clone(), amount, why, true))
}
