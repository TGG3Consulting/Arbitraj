//! Файл: core/cash_accepted.rs
//! Что делает: решение 405 (t191, ревью 4 Б2, ревью 5 Н1) — признак «вывод части возврата USDT принят площадкой»:
//! площадка ответила на запрос вывода созданным выводом (transfers.rs go: `created` — факт ответа API), значит деньги с
//! неё уже списаны, и резерв этой части (cash_return_hold.rs) уменьшается сразу, а не ждёт хеша вывода (у биржи хеш приходит
//! через 11–89 с: всё это время резерв «идёт» стоял поверх уже уменьшившегося свободного, и перегон другой части —
//! другой монеты, без докупки — видел 0 и не отправлялся).
//! Запись — в учёте сделки (Deal.usdt_accepted, сохраняется ledger::save): ID перевода, площадка-отправитель, сумма
//! вывода и сумма части «идёт» на момент ответа (по ней запись узнаёт свою часть); решение 624 — ID и хеш вывода: по ним
//! после перезапуска бот сам выясняет, дошёл ли он. Ревью 5, Н1: не выяснил — «не вернулись» на ту же сумму
//! (cash_return_state/restart.rs) — запись остаётся, и резерв такой части тоже уменьшается на принятое (деньги ушли); «не вернулись» без принятого вывода — в резерве целиком (решение
//! Тиграна 18.11). Пишется только у перегонов USDT сделок (transfers::send_as; есть своя сделка с частью «идёт» на
//! этой площадке — cash_return_hold::owner_of); ручной перевод USDT и переводы монеты — нет.
//! Снимается: вывод отклонён после принятия (WithdrawRejected в статусе — деньги вернулись) — unmark; часть закончена
//! («вернулись», «перегнано вручную» — cash_return_state::set → forget_finished); кусок закончился (сумма части стала
//! другой) — при следующей записи (mark) устаревшие снимаются, при чтении не считаются.
//! Ревью 6: запись части заменяется (mark), новая попытка части её снимает (new_attempt); в базу — текущая запись
//! учёта (persist, без затирания параллельной правки в памяти).
//! Кто вызывает: transfers.rs (mark, unmark), cash_return_hold.rs (sent_of), cash_return_state.rs (forget_finished),
//! manual_cash.rs, cash_return_attempt.rs, cash_return_pieces.rs (new_attempt).
//! От чего зависит: cash_return_hold.rs (owner_of), cash_return_parts.rs, persist.rs, ledger.rs (KIND), view.rs, engine.rs.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::VenueId;

use super::cash_return_parts::Spot;
use super::cash_return_state::UsdtReturn;
use super::cash_transfer::clue::Clue;
use super::deal::Deal;
use super::engine::{Core, lk};

/// Принятый площадкой вывод части.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Accepted {
    /// ID перевода (перегон «<сделка>u…»).
    pub relay: String,
    /// Площадка-отправитель.
    pub from: VenueId,
    /// Сумма вывода (списана с площадки).
    pub qty: Decimal,
    /// Сумма части «идёт» на момент ответа площадки.
    pub part: Decimal,
    /// Решение 624: чем найти вывод после перезапуска (ID, хеш); пусто — запись до этого решения.
    #[serde(default, skip_serializing_if = "Clue::is_empty")]
    pub clue: Clue,
    /// После перезапуска бот проверяет, дошёл ли вывод (cash_return_state/restart.rs) — для экрана.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checking: bool,
    /// Решение 770: валюта части; None — основная валюта площадки.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cur: Option<String>,
    /// Решение 770: номер части на площадке; None — первая.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
}

impl Accepted {
    /// Место части, чей это вывод. Ошибок нет.
    pub fn spot(&self) -> Spot {
        Spot { at: self.from.clone(), no: self.no }
    }

    /// Вывод этой части: то же место, та же сумма части, и валюта не другая (у старых записей она не названа). Ошибок нет.
    pub fn is_of(&self, p: &UsdtReturn) -> bool {
        self.spot() == p.spot() && self.part == p.amount() && (self.cur.is_none() || p.cur().is_none() || self.cur.as_deref() == p.cur())
    }
}

/// Что делает: площадка приняла вывод перегона `relay` (см. шапку) — запись в учёт сделки и сохранение. Решение 770: часть — по номеру
/// в ID перегона, запись другой части той же площадки остаётся. Принимает:
/// ядро, ID перевода, площадку, сумму вывода и след — чем его найти после перезапуска: он в той же записи, что и «принят», иначе процесс, упавший между двумя, вывода уже не нашёл бы.
/// Ошибок нет: перевод не перегон части «идёт» — ничего.
pub async fn mark(core: &Core, relay: &str, from: &VenueId, qty: Decimal, clue: Clue) {
    let Some(deal) = super::cash_return_hold::owner_of(core, relay) else {
        return;
    };
    let listed = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(&deal) else {
            return;
        };
        let spot = super::relay_owner::spot(&deal, relay, from);
        let Some(UsdtReturn::Pending { amount, cur, .. }) =
            super::cash_return_parts::part(d, &spot).cloned()
        else {
            return;
        };
        // Ревью 6, Н1: запись части ЗАМЕНЯЕТСЯ (у части на площадке — одна текущая попытка): прежние записи этой
        // площадки — от прошлых попыток или законченных кусков — снимаются.
        d.usdt_accepted.retain(|a| a.spot() != spot);
        d.usdt_accepted.push(Accepted {
            relay: relay.to_string(),
            from: from.clone(),
            qty,
            part: amount,
            clue,
            checking: false,
            cur,
            no: spot.no,
        });
        d.cash.is_some()
    };
    // Решение 770: у вывода есть номер биржи — такой же вывод другой части больше не ждёт.
    if listed {
        core.inner.cash_twins.moved();
    }
    persist(core, &deal).await;
}

/// Что делает: ревью 6, Н1 — новая попытка части на площадке («не вернулись» / «ждёт повтора» → «идёт»: «Перегнать»,
/// повтор; manual_cash.rs, cash_return_attempt.rs claim, cash_return_pieces.rs start_manual) — записи «вывод принят»
/// прошлых попыток этой площадки снимаются: прошлый вывод мог быть отменён площадкой без живого цикла перевода
/// (после перезапуска unmark некому звать), и запись держала бы резерв 0 при деньгах на площадке. Вызывается под
/// замком учёта, до put «идёт». Решение 611: след «площадка вывод приняла» остаётся (doubt.rs). Принимает: сделку,
/// место части. Ошибок нет.
pub fn new_attempt(d: &mut Deal, spot: impl Into<Spot>) {
    let spot = spot.into();
    super::cash_return_state::doubt::remember(d, &spot);
    d.usdt_accepted.retain(|a| a.spot() != spot);
}

/// Что делает: вывод отклонён после принятия — деньги снова на площадке: запись снимается. Принимает: ядро, ID
/// перевода. Ошибок нет.
pub async fn unmark(core: &Core, relay: &str) {
    let Some(deal) = super::cash_return_hold::owner_of(core, relay) else {
        return;
    };
    {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(&deal) else {
            return;
        };
        let before = d.usdt_accepted.len();
        d.usdt_accepted.retain(|a| a.relay != relay);
        if d.usdt_accepted.len() == before {
            return;
        }
    }
    persist(core, &deal).await;
}

/// Что делает: ревью 6, М1 — правка сделана в учёте в памяти под замком; в базу и интерфейс уходит ТЕКУЩАЯ запись
/// учёта (читается в момент записи), а не копия, снятая до параллельной правки: ledger::save вставляет переданную
/// копию и в память — им здесь не пользуемся, чтобы не затереть параллельную правку. Сделку поправили, пока шла запись, —
/// пишется снова (ledger_now.rs write). Зовёт и manual_own/human_hold.rs note (587). Принимает: ядро, ID сделки. Ошибок нет:
/// сбой базы — в журнал.
pub(super) async fn persist(core: &Core, id: &str) {
    match super::ledger::write(core, id).await {
        Ok(Some(rec)) => {
            if let Ok(v) = serde_json::to_value(super::cash_return_state::shown(&rec)) {
                core.inner.live.send(super::view::CoreEvent::Deal(v));
            }
        }
        Ok(None) => {}
        Err(e) => {
            let text = format!("Сделка {id} не сохранена: {e}");
            let deps = &core.inner.deps;
            deps.log(crate::storage::journal::Level::Error, "core.ledger", None, text, None).await;
        }
    }
}

/// Что делает: часть закончена («вернулись», «перегнано вручную») — записи этой площадки не нужны (вызывается под
/// замком учёта в cash_return_state::set, перед сохранением). Принимает: сделку, место части. Ошибок нет.
pub fn forget_finished(d: &mut Deal, spot: &Spot) {
    d.usdt_accepted.retain(|a| a.spot() != *spot);
}

/// Что делает: сколько уже списано площадкой по части сделки (принятые выводы её перегонов при той же
/// сумме части — «идёт» или ставшая после перезапуска «не вернулись»). Принимает: сделку, часть.
/// Возвращает: (сумма, ID перегонов — у них хеш-признак cash_return_hold не считается второй раз). Ошибок нет.
pub fn sent_of(d: &Deal, part: &UsdtReturn) -> (Decimal, Vec<String>) {
    let mut sum = Decimal::ZERO;
    let mut ids = vec![];
    for a in d.usdt_accepted.iter().filter(|a| a.is_of(part)) {
        sum += a.qty;
        ids.push(a.relay.clone());
    }
    (sum, ids)
}
