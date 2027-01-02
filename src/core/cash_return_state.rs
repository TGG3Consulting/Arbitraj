//! Файл: core/cash_return_state.rs
//! Что делает: состояние возврата выручки USDT закрытой сделки на площадку покупки (решение 138) — поле
//! Deal.usdt_return: идёт / ждёт повтора (решение 163) / вернулись / не вернулись / перегнано вручную (решение 163).
//! Плюс страховка: «USDT не вернулись» — журнал (core.usdt_not_returned), событие Telegram usdt.not_returned, строка
//! на экране «Сделки» (по полю сделки) и запись с кнопками на экране «Ручное управление» (решение 163,
//! core/manual_cash.rs; в Telegram — событием manual.record).
//! Решение 227: состояние — у каждой ЧАСТИ возврата (часть = площадка, где лежат USDT; cash_return_parts.rs): set и
//! mark_not_returned меняют часть по её площадке, остальные части не трогают. Решение 624: возврат, прерванный перезапуском, —
//! restart.rs (что с выводом, выясняет бот: search.rs, trace.rs), «дольше срока» — late.rs.
//! Решение 770: у каждого состояния — валюта части (cur; None — основная валюта площадки-отправителя) и её номер на
//! площадке (no; None — первая): две части одной биржи бывают в разных валютах. Одна валюта — полей в записи нет.
//! Решение 236: set вносит затраты части «вернулись» в итог сделки (deal_return_cost.rs) и отправляет отложенное
//! deal.closed, когда возврат закончен (deal_closed.rs); решение 394 (ревью 3, Н4) — и «Итог группы» (group_notice.rs).
//! Кто вызывает: core/cash_return_deal.rs (шаг после закрытия), core/ledger_load.rs (restart — возврат, прерванный
//! перезапуском), core/manual_halted.rs («Продано вручную» — возврата нет по решению 100), core/cash_return_retry.rs
//! (повторы, решение 163), core/manual_cash.rs («Перегнать», «Перегнано вручную»).
//! От чего зависит: deal.rs, engine.rs, ledger.rs (save), deps.rs (журнал, уведомления), deal_return_cost.rs, deal_closed.rs.
//! Настройки: нет (событие включается на экране уведомлений).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::VenueId;
use crate::storage::journal::Level;

use super::cash_return_parts::Spot;
use super::engine::{Core, lk};

mod change;
pub mod commit;
pub mod converting;
pub mod doubt;
pub mod late;
pub mod restart;
mod rounds;
mod search;
pub mod trace;
pub use change::{Account, Change, Prior, Swapped, shown};
pub use converting::{Button, Label, Swap};
pub use doubt::{CHECK, Why, settle};

/// Решение 770: один исполненный обмен валют возврата — что, на что, сколько и где.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwapDone {
    pub at: VenueId,
    pub give: String,
    pub take: String,
    /// Отдано, в give.
    pub given: Decimal,
    /// Получено, в take.
    pub got: Decimal,
    /// Комиссия в третьей монете, в валюте сети.
    pub fee: Decimal,
    /// Не обменяно: меньше шага или минимума ордера, лежит на бирже в give.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<Decimal>,
}

/// Поле с нулём в запись не идёт. Ошибок нет.
fn none(n: &u32) -> bool {
    *n == 0
}

/// Возврат выручки USDT сделки на площадку покупки (решение 138).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UsdtReturn {
    /// Перегон начат и ещё не закончился: сумма, откуда, куда.
    Pending {
        amount: Decimal,
        from: VenueId,
        to: VenueId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cur: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no: Option<u32>,
        /// Решение 770: вывод ещё не запрашивался (впереди обмен).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unasked: bool,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cur: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no: Option<u32>,
        /// Решение 770: затраты возврата и обмена в валюте сети на момент завершения шага.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost: Option<Decimal>,
        /// Решение 770: обмены этой части.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        swaps: Vec<SwapDone>,
        /// Решение 770: остаток обмена меньше шага ордера — валюта и сумма, лежит на бирже.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rest: Option<(String, Decimal)>,
    },
    /// Не вернулись и бот сам не вернёт: сумма, где лежат, почему. Нужен перегон человеком.
    NotReturned {
        /// Фактический итог сделки на момент отказа этой части. Старые записи не содержат снимка.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_at_failure: Option<Decimal>,
        amount: Decimal,
        at: VenueId,
        why: String,
        /// Решение 611: перевод мог уйти (doubt.rs). None — старая запись: по словам причины.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        maybe_sent: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cur: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no: Option<u32>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cur: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no: Option<u32>,
    },
    /// Решение 770: обмен валют на пути возврата — до вывода (after = нет) или после прихода (converting.rs). Сделка до его конца не закрыта.
    Converting {
        /// Сколько меняем, в give: деньги только этой сделки.
        amount: Decimal,
        give: String,
        take: String,
        /// Где деньги сейчас.
        at: VenueId,
        /// Чья это часть возврата; from = to — обмен на месте, вывода после него нет.
        from: VenueId,
        to: VenueId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cur: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no: Option<u32>,
        after: bool,
        /// Уже отдано (в give), получено (в take), комиссия в третьей монете (в валюте сети).
        given: Decimal,
        got: Decimal,
        fee: Decimal,
        /// Номер ордера обмена.
        n: u32,
        /// Обмен кошельком DEX: транзакций подряд, стоивших газа и ничего не давших. Переживает перезапуск на любом шаге; у вошедшей — снова ноль.
        #[serde(default, skip_serializing_if = "none")]
        burnt: u32,
        step: Swap,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cur: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no: Option<u32>,
    },
}

/// Текст страховки «USDT не вернулись». Аудит USDT/USDC (29.11.2026): монета — та, в которой лежит выручка части
/// (`unit`: proceeds_ledger::unit_of — USDC у base_dex), а не всегда USDT. Принимает: id сделки, сумму, где лежат,
/// причину, монету. Ошибок нет.
pub fn not_returned_text(
    deal: &str,
    amount: Decimal,
    at: &VenueId,
    why: Why,
    unit: &str,
) -> String {
    format!(
        "{unit} не вернулись: сделка {deal}, {} лежат на {} — {}. {}",
        crate::notify::human::amount(amount, unit),
        crate::notify::human::venue(&at.0),
        why.text,
        super::manual_cash_credit::by_hand(why)
    )
}

/// Что делает: монета выручки части сделки `deal` (proceeds_ledger::unit_in); сделки нет в учёте —
/// монета площадки (quote_unit::of). Принимает: ядро, id сделки, место части. Ошибок нет.
pub fn unit(core: &Core, deal: &str, spot: impl Into<Spot>) -> String {
    let spot = spot.into();
    let found = lk(&core.inner.deals)
        .get(deal)
        .map(|d| super::proceeds_ledger::unit_in(core, d, &spot));
    found.unwrap_or_else(|| super::quote_unit::of(core, &spot.at))
}

/// Страховка: журнал (Error, core.usdt_not_returned) и событие usdt.not_returned. Принимает: ядро, id сделки,
/// сумму, место части, причину. Ошибок нет.
pub async fn alarm(core: &Core, deal: &str, amount: Decimal, spot: impl Into<Spot>, why: Why<'_>) {
    let spot = spot.into();
    alarm_in(core, deal, amount, &spot.at, why, &unit(core, deal, &spot)).await;
}

/// Как alarm, валюта — от вызывающего (решение 770: сделка ещё не в учёте). Ошибок нет.
pub(super) async fn alarm_in(core: &Core, deal: &str, amount: Decimal, at: &VenueId, why: Why<'_>, unit: &str) {
    logged(core, deal, amount, at, why, unit).await;
    told(core, deal, amount, at, why, unit).await;
}

/// Строка журнала страховки. Принимает: как alarm, монету. Ошибок нет.
async fn logged(core: &Core, deal: &str, amount: Decimal, at: &VenueId, why: Why<'_>, unit: &str) {
    let text = not_returned_text(deal, amount, at, why, unit);
    core.inner.deps.log(Level::Error, "core.usdt_not_returned", Some(&at.0), &text, None).await;
}

/// Извещение страховки. Принимает: как logged. Ошибок нет.
async fn told(core: &Core, deal: &str, amount: Decimal, at: &VenueId, why: Why<'_>, unit: &str) {
    use crate::notify::human as h;
    // Решение 164: в Telegram — по-человечески, id сделки внизу. Аудит Base/Ethereum: монета площадки, где лежат.
    let tg = h::Msg::new(h::WARN, format!("{unit} не вернулись на площадку покупки"))
        .kv("Сумма", format!("{} — лежат на {}", h::amount(amount, unit), h::venue(&at.0)))
        .reason(why.text)
        .todo(super::manual_cash_credit::by_hand(why))
        .id(deal)
        .render();
    core.inner.deps.notify("usdt.not_returned", Some(&at.0), &tg).await;
}

/// Ставит состояние части возврата (по месту состояния: площадка и номер, решения 227, 770) закрытой сделке в учёте (память, SQLite, интерфейс) с записью в хронологию.
/// Принимает: ядро, id сделки, состояние, текст для хронологии («» — без записи). Ошибок нет: сделки нет — ничего.
/// Решение 236: часть стала «вернулись» — её затраты вычитаются из итога сделки (deal_return_cost.rs: итог дня,
/// статистика монеты, журнал); возврат закончен — уходит отложенное уведомление deal.closed (deal_closed.rs).
pub async fn set(core: &Core, deal: &str, state: UsdtReturn, note: &str) {
    set_if(core, deal, state, note, If::Any).await;
}

/// Решение 770: при каком нынешнем состоянии части его меняют.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum If {
    Any,
    /// Вывода части ещё не просили: её ведёт задача cash_return_unasked.rs, а человек мог закрыть часть, пока та считала маршрут.
    Unasked,
}

/// Как set, но только если часть сейчас в состоянии `now`: проверка и запись — под одним замком. Возвращает: нет — часть уже другая (или сделки нет), ничего не изменено. Ошибок нет.
pub(super) async fn set_if(core: &Core, deal: &str, state: UsdtReturn, note: &str, now: If) -> bool {
    let (d, delta, notice, total) = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(deal) else {
            return false;
        };
        if now == If::Unasked && super::cash_return_parts::part(d, &state.spot()).and_then(UsdtReturn::unasked).is_none() {
            return false;
        }
        // Решение 405 (ревью 5, Н1): часть закончена — записи «вывод принят» этой площадки не нужны (cash_accepted.rs);
        // «не вернулись» и повторы — остаются (деньги принятого вывода ушли, резерв их не держит).
        if state.finished() {
            super::cash_accepted::forget_finished(d, &state.spot());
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
    true
}

/// Не вернулись: состояние сделки + страховка. Принимает: ядро, id сделки, сумму, место части, причину. Ошибок нет.
pub async fn mark_not_returned(core: &Core, deal: &str, amount: Decimal, spot: impl Into<Spot>, why: Why<'_>) {
    lost(core, deal, amount, spot.into(), why, If::Any).await;
}

/// Решение 770: то же, но только в состоянии `now`. Часть тем временем закрыл человек — его ответ остаётся, и страховки нет. Ошибок нет.
pub(super) async fn lost(core: &Core, deal: &str, amount: Decimal, spot: Spot, why: Why<'_>, now: If) {
    let full = lk(&core.inner.deals).get(deal).map(|d| settle(d, &spot, why));
    let (text, maybe) = full.unwrap_or_else(|| (why.text.to_string(), why.maybe));
    let why = Why { text: &text, maybe };
    let line = not_returned_text(deal, amount, &spot.at, why, &unit(core, deal, &spot));
    if set_if(core, deal, why.state(amount, &spot), &line, now).await {
        alarm(core, deal, amount, &spot, why).await;
    }
}
