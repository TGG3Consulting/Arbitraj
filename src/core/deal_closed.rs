//! Файл: core/deal_closed.rs
//! Что делает: уведомление deal.closed о закрытии сделки (вынесено из ledger.rs). Текст — deal_text.rs (решение 164),
//! строки «без потолка» — deal_ceiling.rs (решение 216), чат по знаку факта — notify/routes.rs (решение 176).
//! Решение 236: закрытая сделка, у которой возврат выручки USDT ещё идёт, уведомление не шлёт сразу — причина
//! закрытия сохраняется в Deal.closed_notice (переживает перезапуск), и deal.closed уходит, когда возврат закончен
//! (все части «вернулись», «не вернулись» или «перегнано вручную»): «Факт» — уже с затратами возврата
//! (deal_return_cost.rs), чат «Сделки» / «Неудачные» — по этому факту.
//! Решение 340 (Тигран 16.11): закрытие не ждёт ни Telegram, ни чтения «без потолка» — задание в очередь уведомлений
//! (Notifier::later, notify/queue.rs, по порядку с прочими уведомлениями сделки): текст итога — из копии сделки на
//! момент закрытия, карточка — оттуда же (deal_card.rs), строки «без потолка» — читаются в задании (расчёт к этому
//! моменту только полнее).
//! Решения 394, 672: hold — и у сделки группы докупки, чья выручка ждёт общего возврата группы (coin_group.rs): на кого лягут его
//! затраты, решается следом, остальным сообщение уходит сразу (deal_closed_group.rs).
//! Кто вызывает: ledger.rs (finish), deal_closed_group.rs, cash_return_state.rs (set), cash_return_state/{commit,restart}.rs, ledger_load.rs.
//! От чего зависит: deal.rs, deal_text.rs, deal_ceiling.rs, deal_card.rs, deal_return_cost.rs, deps.rs (уведомления),
//! notify/dispatch_queue.rs (later), notify/dispatch_role.rs (tagged_now), notify/alert_card.rs (Snap).
//! Настройки: нет (событие deal.closed включается на экране уведомлений).

use crate::notify::alert_card::Snap;
use crate::notify::human as h;
use crate::notify::routes::Tag;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Что делает: отправляет deal.closed — заданием очереди уведомлений (решение 340: вызывающий не ждёт). Принимает:
/// ядро, сделку (с шагом и итогом), причину закрытия. Ошибок нет.
pub async fn send(core: &Core, deal: &Deal, why: &str) {
    post(core, deal, why, false);
}

/// То же; kept — причина ещё в сделке (ready): снимается после отправки. Ошибок нет.
pub(super) fn post(core: &Core, deal: &Deal, why: &str, kept: bool) {
    // Решение 176: закрытая плюсовая — ещё в чат «Сделки», минусовая — в «Неудачные» (notify/routes.rs).
    let tag = match super::deal_text::outcome(deal) {
        Some(true) => Tag::Profit,
        Some(false) => Tag::Loss,
        None => Tag::Plain,
    };
    // Решение 340: копия сделки и карточка — на момент закрытия.
    let snap = Snap::of(&deal.id, Some(super::deal_card::card(deal)));
    let n = core.inner.deps.notifier.clone();
    let v = deal.direction.buy_on.0.clone();
    let (c, d, w, nn, vv) = (
        core.clone(),
        deal.clone(),
        why.to_string(),
        n.clone(),
        v.clone(),
    );
    let job = async move {
        // Решение 216: у закрытой — строки расчёта «без потолка» (одно чтение SQLite по id сделки).
        let ceil = super::deal_ceiling::of_closed(&c, &d).await;
        let tg = super::deal_text::closed(&d, &w, ceil.as_ref());
        nn.tagged_now("deal.closed", Some(&vv), &tg, tag).await;
        if kept {
            sent(&c, std::slice::from_ref(&d.id)).await;
        }
    };
    n.later("deal.closed", Some(&v), snap, job);
}

/// Что делает: решение 624 — отложенные deal.closed многих сделок разом (возвраты, выясненные после перезапуска): одна сделка —
/// обычное сообщение, несколько — сводка со строкой на сделку, в те же чаты. Принимает: ядро, сделки с причинами (ready). Ошибок нет.
pub async fn send_all(core: &Core, list: Vec<(Deal, String)>) {
    let [first, _, ..] = list.as_slice() else {
        for (d, why) in &list {
            post(core, d, why, true);
        }
        return;
    };
    let sum: rust_decimal::Decimal = list.iter().filter_map(|(d, _)| d.result_usd).sum();
    let mut m = h::Msg::new(h::INFO, format!("Сделки закрыты, USDT вернулись — {}", list.len()));
    for (d, _) in &list {
        m = m.line(format!("{}: итог {}", d.id, h::signed_usd(d.result_usd.unwrap_or_default())));
    }
    let tag = if sum.is_sign_negative() { Tag::Loss } else { Tag::Profit };
    let text = m.kv("Вместе", h::signed_usd(sum)).render();
    let venue = first.0.direction.buy_on.0.clone();
    let (n, snap) = (core.inner.deps.notifier.clone(), Snap::of(&first.0.id, None));
    let (nn, v) = (n.clone(), venue.clone());
    let (c, ids): (Core, Vec<String>) = (core.clone(), list.iter().map(|(d, _)| d.id.clone()).collect());
    let job = async move {
        nn.tagged_now("deal.closed", Some(&v), &text, tag).await;
        sent(&c, &ids).await;
    };
    n.later("deal.closed", Some(&venue), snap, job);
}

/// Отложенное уведомление готово, причина остаётся в сделке до отправки (sent): обрыв — после запуска уйдёт снова, повтор лучше
/// потери. Принимает: сделку. Возвращает: причину закрытия или None. Ошибок нет.
pub fn ready(deal: &Deal) -> Option<String> {
    let waits = deal.group.as_ref().is_some_and(|g| g.wait.is_some());
    if deal.step != Step::Closed || waits || super::deal_return_cost::in_progress(deal) {
        return None;
    }
    deal.closed_notice.clone()
}

/// Уведомления отправлены — причины снимаются. Ошибок нет.
async fn sent(core: &Core, ids: &[String]) {
    for id in ids {
        let had = lk(&core.inner.deals).get_mut(id).and_then(|d| d.closed_notice.take());
        if had.is_some() {
            super::ledger::save_now(core, id).await;
        }
    }
}

/// Что делает: решение 236 — откладывает deal.closed закрытой сделки, пока возврат USDT идёт (причина — в
/// Deal.closed_notice, строка в хронологию). Принимает: сделку (после подготовки возврата в ledger::finish), шаг, причину.
/// Возвращает: true — отложено (сейчас не слать). Ошибок нет.
pub fn hold(deal: &mut Deal, step: Step, why: &str) -> bool {
    // Решения 394, 672 (докупка): выручка ждёт общего возврата группы — уведомление того, на кого лягут его затраты, после него
    // (факт с ними и итог группы); прочим — сразу, как это выяснится (deal_closed_group.rs). Без группы — как раньше.
    let waits = deal.group.as_ref().filter(|g| g.wait.is_some()).map(|g| g.id == deal.id);
    if step != Step::Closed || !(super::deal_return_cost::in_progress(deal) || waits.is_some()) {
        return false;
    }
    deal.closed_notice = Some(why.to_string());
    deal.note(if waits == Some(false) {
        "Уведомление о закрытии: лягут на сделку затраты общего возврата группы — после него, нет — сразу (решение 672)"
    } else {
        "Уведомление о закрытии — после возврата USDT: факт с его затратами (решение 236)"
    });
    true
}

/// Что делает: отложенное уведомление готово — возврат больше не идёт; забирает причину из сделки.
/// Принимает: сделку. Возвращает: причину закрытия (слать deal.closed) или None. Ошибок нет.
pub fn take_ready(deal: &mut Deal) -> Option<String> {
    if super::deal_return_cost::in_progress(deal) {
        return None;
    }
    deal.closed_notice.take()
}
