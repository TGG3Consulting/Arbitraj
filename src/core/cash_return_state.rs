//! Файл: core/cash_return_state.rs
//! Что делает: состояние возврата выручки USDT закрытой сделки на площадку покупки (решение 138) — поле
//! Deal.usdt_return: идёт / ждёт повтора (решение 163) / вернулись / не вернулись / перегнано вручную (решение 163).
//! Плюс страховка: «USDT не вернулись» — журнал (core.usdt_not_returned), событие Telegram usdt.not_returned, строка
//! на экране «Сделки» (по полю сделки) и запись с кнопками на экране «Ручное управление» (решение 163,
//! core/manual_cash.rs; в Telegram — событием manual.record).
//! Решение 227: состояние — у каждой ЧАСТИ возврата (часть = площадка, где лежат USDT; cash_return_parts.rs): set,
//! mark_not_returned и on_restart меняют часть по её площадке, остальные части не трогают.
//! Решение 236: set вносит затраты части «вернулись» в итог сделки (deal_return_cost.rs) и отправляет отложенное
//! deal.closed, когда возврат закончен (deal_closed.rs); решение 394 (ревью 3, Н4) — и «Итог группы» (group_notice.rs).
//! Кто вызывает: core/cash_return_deal.rs (шаг после закрытия), core/ledger.rs (load — возврат, прерванный
//! перезапуском), core/manual_halted.rs («Продано вручную» — возврата нет по решению 100), core/cash_return_retry.rs
//! (повторы, решение 163), core/manual_cash.rs («Перегнать», «Перегнано вручную»).
//! От чего зависит: deal.rs, engine.rs, ledger.rs (save), deps.rs (журнал, уведомления), deal_return_cost.rs, deal_closed.rs.
//! Настройки: нет (событие включается на экране уведомлений).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::VenueId;
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::{Core, lk};

/// Возврат выручки USDT сделки на площадку покупки (решение 138).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UsdtReturn {
    /// Перегон начат и ещё не закончился: сумма, откуда, куда.
    Pending {
        amount: Decimal,
        from: VenueId,
        to: VenueId,
    },
    /// Вернулись: запрошено к выводу amount, на площадке покупки зачислено credited. Решение 236: sent — ушло с
    /// площадки после округления до точности вывода (остаток amount − sent лежит на площадке-отправителе — не затрата);
    /// fee_usd — затраты вывода не в монете возврата (газ кошелька DEX — газовая монета сети, dex.gas_ticker) в единице
    /// учёта; комиссия в монете возврата уже в sent − credited.
    /// None у обоих — запись до решения 236 (затраты возврата — amount − credited, газа в записи нет).
    Done {
        amount: Decimal,
        credited: Decimal,
        from: VenueId,
        to: VenueId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sent: Option<Decimal>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fee_usd: Option<Decimal>,
    },
    /// Не вернулись и бот сам не вернёт: сумма, где лежат, почему. Нужен перегон человеком.
    NotReturned {
        /// Фактический итог сделки на момент отказа этой части. Старые записи не содержат снимка.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_at_failure: Option<Decimal>,
        amount: Decimal,
        at: VenueId,
        why: String,
    },
    /// Решение 163: перегон не состоялся, а прежний вывод точно не ушёл — ждёт повтора через usdt.return_retry_s.
    /// tries — сколько повторов уже сделано (первая попытка при закрытии не считается), why — причина последнего сбоя.
    /// Переживает перезапуск: задача повторов поднимается при запуске (cash_return_retry::resume).
    Retrying {
        amount: Decimal,
        from: VenueId,
        to: VenueId,
        tries: u64,
        why: String,
    },
    /// Решение 163: «Перегнано вручную» — человек перевёл USDT сам; by — кто нажал (журнал и хронология).
    /// Решение 236, дополнение п. 2: credited — сколько зачислено на площадке покупки (ответ человека); затраты возврата
    /// части = amount − credited (deal_return_cost.rs). None — человек не знает (или запись до дополнения): затраты
    /// неизвестны, в итог не входят.
    Manual {
        amount: Decimal,
        at: VenueId,
        to: VenueId,
        by: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credited: Option<Decimal>,
    },
}

/// Текст страховки «USDT не вернулись». Аудит USDT/USDC (29.11.2026): монета — та, в которой лежит выручка части
/// (`unit`: proceeds_ledger::unit_of — USDC у base_dex), а не всегда USDT. Принимает: id сделки, сумму, где лежат,
/// причину, монету. Ошибок нет.
pub fn not_returned_text(
    deal: &str,
    amount: Decimal,
    at: &VenueId,
    why: &str,
    unit: &str,
) -> String {
    format!(
        "{unit} не вернулись: сделка {deal}, {} лежат на {} — {why}. Перегоните на площадку покупки вручную",
        crate::notify::human::amount(amount, unit),
        crate::notify::human::venue(&at.0)
    )
}

/// Что делает: монета выручки части сделки `deal` на площадке `at` (proceeds_ledger::unit_of); сделки нет в учёте —
/// монета площадки (quote_unit::of). Принимает: ядро, id сделки, площадку. Ошибок нет.
pub fn unit(core: &Core, deal: &str, at: &VenueId) -> String {
    let found = lk(&core.inner.deals)
        .get(deal)
        .map(|d| super::proceeds_ledger::unit_in(core, d, at));
    found.unwrap_or_else(|| super::quote_unit::of(core, at))
}

/// Страховка: журнал (Error, core.usdt_not_returned) и событие usdt.not_returned. Принимает: ядро, id сделки,
/// сумму, где лежат, причину. Ошибок нет.
pub async fn alarm(core: &Core, deal: &str, amount: Decimal, at: &VenueId, why: &str) {
    let unit = unit(core, deal, at);
    let text = not_returned_text(deal, amount, at, why, &unit);
    let deps = &core.inner.deps;
    deps.log(
        Level::Error,
        "core.usdt_not_returned",
        Some(&at.0),
        &text,
        None,
    )
    .await;
    // Решение 164: в Telegram — по-человечески, id сделки внизу. Аудит Base/Ethereum: монета площадки, где лежат.
    let tg = crate::notify::human::Msg::new(
        crate::notify::human::WARN,
        format!("{unit} не вернулись на площадку покупки"),
    )
    .kv(
        "Сумма",
        format!(
            "{} — лежат на {}",
            crate::notify::human::amount(amount, &unit),
            crate::notify::human::venue(&at.0)
        ),
    )
    .reason(why)
    .todo(format!("перегнать {unit} на площадку покупки вручную"))
    .id(deal)
    .render();
    deps.notify("usdt.not_returned", Some(&at.0), &tg).await;
}

/// Ставит состояние части возврата (по площадке состояния, решение 227) закрытой сделке в учёте (память, SQLite, интерфейс) с записью в хронологию.
/// Принимает: ядро, id сделки, состояние, текст для хронологии («» — без записи). Ошибок нет: сделки нет — ничего.
/// Решение 236: часть стала «вернулись» — её затраты вычитаются из итога сделки (deal_return_cost.rs: итог дня,
/// статистика монеты, журнал); возврат закончен — уходит отложенное уведомление deal.closed (deal_closed.rs).
pub async fn set(core: &Core, deal: &str, state: UsdtReturn, note: &str) {
    let (d, delta, notice, total) = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(deal) else {
            return;
        };
        // Решение 405 (ревью 5, Н1): часть закончена — записи «вывод принят» этой площадки не нужны (cash_accepted.rs);
        // «не вернулись» и повторы — остаются (деньги принятого вывода ушли, резерв их не держит).
        if state.finished() {
            super::cash_accepted::forget_finished(d, state.venue());
        }
        // Решение 227: часть — по площадке состояния (первая или остальная).
        super::cash_return_parts::put(d, state);
        if !note.is_empty() {
            d.note(note.to_string());
        }
        let delta = super::deal_return_cost::apply(d);
        let notice = super::deal_closed::take_ready(d);
        // Решение 394 (ревью 3, Н4): «Итог группы» носителя общего возврата, уже известившего о закрытии; без группы —
        // ничего.
        let total = if d.group.is_some() {
            super::group_notice::take(d)
        } else {
            None
        };
        (d.clone(), delta, notice, total)
    };
    super::ledger::save_now(core, deal).await;
    super::deal_return_cost::after(core, &d, delta).await;
    if let Some(why) = notice {
        super::deal_closed::send(core, &d, &why).await;
    }
    if let Some(t) = total {
        Box::pin(super::group_notice::send(core, &d, &t)).await;
    }
}

/// Не вернулись: состояние сделки + страховка. Принимает: ядро, id сделки, сумму, где лежат, причину. Ошибок нет.
pub async fn mark_not_returned(core: &Core, deal: &str, amount: Decimal, at: &VenueId, why: &str) {
    let text = not_returned_text(deal, amount, at, why, &unit(core, deal, at));
    let state = UsdtReturn::NotReturned {
        amount,
        at: at.clone(),
        result_at_failure: None,
        why: why.to_string(),
    };
    set(core, deal, state, &text).await;
    alarm(core, deal, amount, at, why).await;
}

/// После перезапуска: часть возврата «идёт» у закрытой сделки — задача перегона потеряна вместе с памятью. Перевод мог
/// уйти: не повторяем, а ставим «не вернулись» со страховкой — каждой такой части (решение 227). Принимает: ядро,
/// сделку (из базы). Возвращает: true — состояние изменено (сохранить). Ошибок нет.
pub async fn on_restart(core: &Core, d: &mut Deal) -> bool {
    let lost: Vec<(Decimal, VenueId)> = super::cash_return_parts::all(d)
        .into_iter()
        .filter_map(|p| match p {
            UsdtReturn::Pending { amount, from, .. } => Some((*amount, from.clone())),
            _ => None,
        })
        .collect();
    let why = "возврат прерван перезапуском — проверьте на обеих площадках, ушёл ли перевод";
    for (amount, from) in &lost {
        let u = super::proceeds_ledger::unit_in(core, d, from);
        d.note(not_returned_text(&d.id, *amount, from, why, &u));
        let state = UsdtReturn::NotReturned {
            amount: *amount,
            at: from.clone(),
            result_at_failure: None,
            why: why.to_string(),
        };
        super::cash_return_parts::put(d, state);
        alarm(core, &d.id, *amount, from, why).await;
    }
    !lost.is_empty()
}
