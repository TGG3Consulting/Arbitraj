//! Файл: core/cash_return_retry.rs
//! Что делает: повтор возврата выручки USDT закрытой сделки на площадку покупки (решение 163, Тигран 05.11.2026).
//! Живой случай: DOGE bingx → mexc закрыта с прибылью, возврат 83.10 USDT mexc → bingx отказан MEXC 16021
//! («pre-crediting assets temporarily unavailable for withdrawal») — «не вернулись», бот больше не пытался.
//! Теперь: перегон не состоялся, а прежний вывод точно не ушёл (retry_safe: площадка отказала или сбой до вывода) —
//! повтор каждые usdt.return_retry_s секунд, не больше usdt.return_retries_max повторов; сумма каждого повтора —
//! ровно сумма части (решение 227: не свободный баланс; свободно меньше — попытка ничего не отправляет, кроме нехватки
//! в пределах допуска usdt.return_tolerance_usd — тогда свободный остаток, cash_return_attempt.rs).
//! Решение 227: повторы идут по ЧАСТИ возврата (часть = площадка, где лежат USDT) — у каждой части своя задача. Каждая попытка — журнал (core.usdt_return) и хронология сделки
//! «Возврат USDT: попытка N из M — причина». Все неудачны, исход неизвестен или настроек нет — «не вернулись»:
//! страховка (usdt.not_returned) и запись с кнопками на экране «Ручное управление» (core/manual_cash.rs).
//! Решение 220 (Тигран 08.11): вывод отклонён площадкой (WithdrawRejected) — без повторов при любых настройках: сразу
//! «не вернулись» (USDT остались на площадке) со страховкой, журнал «вывод отклонён — не повторяем».
//! Состояние — в учёте сделки (UsdtReturn::Retrying): после перезапуска повторы продолжаются (resume). Во время
//! попытки состояние «идёт» (Pending): перезапуск посреди попытки — «не вернулись» (перевод мог уйти, повтора нет).
//! Решение 249, дополнение 10.11 (п. 4): перед каждой попыткой правило биржа ↔ биржа перепроверяется — запрещено: не
//! отправляем, «не вернулись» с причиной «запрещено правилом: …» и страховкой; повторов больше нет.
//! Решение 731: биржа закрыла вывод до известного срока — перед повтором ждём его конца (withdraw_closed_cash.rs): состояние остаётся «ждёт
//! повтора» и переживает перезапуск, счёт повторов не растёт.
//! Решение 770: основная валюта биржи — не та, в которой получена выручка: часть ждёт исправления настройки или «не вернулись»
//! (cash_return_drift.rs). Ждать можно днями, поэтому состояние части после ожиданий читается заново; общий возврат группы выше
//! максимума вывода продолжается кусками (cash_return_pieces.rs start_manual).
//! Решение 587: у части с вводом «Продано вручную» повтор — только если вся сумма была видна на счёте (human_hold.rs).
//! Кто вызывает: cash_return_job.rs (сбой первой попытки), engine.rs (resume при запуске), manual_cash.rs.
//! От чего зависит: cash_return_attempt.rs (попытка, захват), cash_return_state.rs, human_hold.rs, cash_return_drift.rs, gateway/urgency.rs.
//! Настройки: usdt.return_retry_s, usdt.return_retries_max (по площадке, где лежат USDT; без значений по умолчанию:
//! не заданы — без повторов, как до решения 163).

use std::time::Duration;

use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::gateway::errors::ErrorCode;
use crate::gateway::urgency::{self, Urgency};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::cash_return_attempt::{attempt, claim, log, named, note, retrying, rule_block};
use super::cash_return_parts::Spot;
use super::cash_return_state::{self as st, Button, UsdtReturn};
use super::engine::{Core, lk};
use super::op_error::OpError;

/// Повторы по настройкам площадки: пауза и сколько повторов всего.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub every: Duration,
    pub max: u64,
}

/// Повторы площадки, где лежат USDT: None — не заданы (или 0). Ошибок нет.
pub fn plan(core: &Core, from: &VenueId) -> Option<Plan> {
    let s = &core.inner.deps.settings;
    let at = At {
        venue: Some(&from.0),
        coin: None,
    };
    let every = s.integer("usdt.return_retry_s", at).ok()?;
    let max = s.integer("usdt.return_retries_max", at).ok()?;
    (max > 0).then(|| Plan {
        every: Duration::from_secs(every),
        max,
    })
}

/// Прежний вывод точно не ушёл (OpError::withdraw_unsent). Ошибок нет.
pub fn retry_safe(e: &OpError) -> bool {
    e.withdraw_unsent()
}

/// Сбой попытки возврата: решает, повторять ли. Принимает: ядро, сделку, выручку (предел суммы), откуда, куда,
/// сколько повторов уже сделано (0 — сбой первой попытки при закрытии), ошибку. Возвращает: true — состояние
/// «ждёт повтора» (вызывающий запускает или продолжает повторы); false — «не вернулись» со страховкой. Ошибок нет.
pub async fn fail(core: &Core, deal: &str, amount: Decimal, way: (impl Into<Spot>, &VenueId), tries: u64, e: &OpError) -> bool {
    fail_if(core, deal, amount, way, tries, e, st::If::Any).await
}

/// То же (решение 770), но только в состоянии `now`: часть уже другая — false, ничего не изменено. Ошибок нет.
pub(super) async fn fail_if(
    core: &Core,
    deal: &str,
    amount: Decimal,
    (spot, to): (impl Into<Spot>, &VenueId),
    tries: u64,
    e: &OpError,
    now: st::If,
) -> bool {
    let spot = spot.into();
    let from = &spot.at;
    let plan = plan(core, from);
    if tries > 0 {
        let of = plan.map(|p| format!(" из {}", p.max)).unwrap_or_default();
        note(
            core,
            deal,
            &format!("Возврат USDT: попытка {tries}{of} — {e}"),
        )
        .await;
    }
    let why = if e.outcome_unknown() {
        format!("исход перегона неизвестен ({e}) — проверьте обе площадки, перевод мог уйти")
    } else if e.message.starts_with(super::cash_return::LITTLE) {
        // Решение 770: повтор откажет так же — решает человек.
        e.message.clone()
    } else if e.code == Some(ErrorCode::WithdrawRejected) {
        // Решение 220: отклонён площадкой (Bitget 40938 «адресная книга») — повтор откажет так же: «не вернулись».
        let t = format!("Сделка {deal}: возврат USDT — вывод отклонён — не повторяем: {e}");
        log(core, Level::Warn, from, t).await;
        format!("вывод отклонён площадкой ({e}) — не повторяем")
    } else if !retry_safe(e) {
        format!(
            "перегон не состоялся: {e} — вывод мог уйти (нет ответа или он не разобран), повтора нет — проверьте обе площадки"
        )
    } else if let Some(t) = super::manual_own::human_hold::no_retry(core, deal, &spot) {
        format!("перегон не состоялся: {e}; {t}")
    } else if let Some(p) = plan.filter(|p| tries < p.max) {
        let text = match tries {
            0 => format!(
                "Возврат USDT не состоялся: {e} — повтор через {} с, повторов не больше {}",
                p.every.as_secs(),
                p.max
            ),
            n => format!(
                "повтор {} из {} через {} с",
                n + 1,
                p.max,
                p.every.as_secs()
            ),
        };
        let state = UsdtReturn::wait_retry(amount, &spot, to.clone(), tries, e.to_string());
        // Повтор > 0: строка «попытка N из M — причина» уже в хронологии и журнале (note).
        let shown = if tries == 0 { text.as_str() } else { "" };
        if !st::set_if(core, deal, state, shown, now).await {
            return false;
        }
        if tries == 0 {
            log(core, Level::Warn, from, format!("Сделка {deal}: {text}")).await;
        }
        return true;
    } else if let Some(p) = plan {
        format!("все {} повторов не удались, последняя причина: {e}", p.max)
    } else {
        if tries == 0 {
            let t = format!(
                "Сделка {deal}: повторы возврата USDT не заданы (usdt.return_retry_s, usdt.return_retries_max) — без повторов"
            );
            log(core, Level::Info, from, t).await;
        }
        format!("перегон не состоялся: {e}")
    };
    st::lost(core, deal, amount, spot, st::Why::of(&why, e), now).await;
    false
}

/// Запускает повторы части отдельной задачей класса Trade (путь сделки). Принимает: ядро, сделку, место части
/// (где лежат USDT). Ошибок нет.
pub fn schedule(core: &Core, deal: &str, spot: &Spot) {
    let (c, d, v) = (core.clone(), deal.to_string(), spot.clone());
    tokio::spawn(urgency::scope(Urgency::Trade, async move {
        run(&c, &d, &v).await
    }));
}

/// После перезапуска: части «ждёт повтора» продолжают повторы с того же счёта (каждая своей задачей). Ошибок нет.
pub fn resume(core: &Core) {
    let parts: Vec<(String, Spot)> = lk(&core.inner.deals)
        .values()
        .flat_map(|d| {
            super::cash_return_parts::all(d)
                .into_iter()
                .filter(|p| p.can_press(Button::Retry))
                .map(|p| (d.id.clone(), p.spot()))
                .collect::<Vec<_>>()
        })
        .collect();
    for (id, spot) in parts {
        schedule(core, &id, &spot);
    }
}

/// Повторы части: пауза, попытка, итог — пока состояние «ждёт повтора» и повторы не кончились. Ошибок нет.
async fn run(core: &Core, deal: &str, spot: &Spot) {
    let from = &spot.at;
    loop {
        let Some((amount, _, to, tries, last)) = retrying(core, deal, spot) else {
            return;
        };
        let part = amount;
        // Ревью 08.11: у старых сделок (до 227) — не больше своей выручки продаж бота на площадке части. Со снимком валют (решение 770) — вся часть.
        let amount = {
            let deals = lk(&core.inner.deals);
            match deals.get(super::cash_return_parts::parse(deal).0) {
                Some(d) => super::cash_return_deal::own_cap(core, d, spot, amount),
                None => amount,
            }
        };
        // Настройки сменились на лету: повторы выключены или их предел уже исчерпан — «не вернулись».
        let Some(p) = plan(core, from).filter(|p| tries < p.max) else {
            let why = match plan(core, from) {
                Some(p) => format!(
                    "все {} повторов не удались, последняя причина: {last}",
                    p.max
                ),
                None => format!(
                    "повторы выключены (usdt.return_retry_s, usdt.return_retries_max не заданы), последняя причина: {last}"
                ),
            };
            return st::mark_not_returned(core, deal, amount, spot, st::Why::unsent(&why)).await;
        };
        tokio::time::sleep(p.every).await;
        super::withdraw_closed_cash::opened(core, from, &format!("Возврат USDT сделки {deal}")).await;
        // Решение 770: основная валюта биржи — не та, в которой получена выручка: ждём исправления, повтор не потрачен.
        if !Box::pin(super::cash_return_drift::settled(core, deal, spot)).await {
            return;
        }
        // Пока ждали, часть могли закрыть («Перегнано вручную») или повторить: прежние сумма и счёт не годятся.
        match retrying(core, deal, spot) {
            None => return,
            Some(now) if now.3 != tries || now.0 != part => continue,
            Some(_) => {}
        }
        // Решение 249, дополнение 10.11 (п. 4): правило могли поменять, пока ждали повтора — запрещено: не отправляем.
        if let Some(why) = rule_block(core, deal, from, &to) {
            return st::mark_not_returned(core, deal, amount, spot, st::Why::unsent(&why)).await;
        }
        let n = tries + 1;
        // Захват попытки: «ждёт повтора» с тем же счётом → «идёт». Вторая задача по той же сделке не пройдёт.
        if !claim(core, deal, spot, tries).await {
            // Решение 770: база не приняла запись — часть ждёт повтора, как ждала; повтор не потрачен.
            if retrying(core, deal, spot).is_some_and(|now| now.3 == tries) {
                continue;
            }
            return;
        }
        // Решение 770: первая попытка ждала из-за валюты биржи — куски общего возврата группы ещё не начаты или не закончены.
        if super::cash_return_drift::marked(core, from, &to) {
            let tag = super::cash_return_pieces::tag();
            if super::cash_return_pieces::start_manual(core, deal, amount, (spot, &to), &tag, super::cash_return::Who::Bot) {
                return;
            }
        }
        match attempt(core, deal, amount, (spot, &to), &format!("u{n}"), super::cash_return::Who::Bot).await {
            Ok((sent, r)) => {
                let cur = named(core, deal, spot, &to);
                let t = format!(
                    "{} вернулись на попытке {n} из {}: {sent} {} → {}, зачислено {}{}",
                    cur.as_deref().unwrap_or("USDT"),
                    p.max,
                    from.0,
                    to.0,
                    r.credited,
                    r.tail(&cur.clone().unwrap_or_else(|| super::quote_unit::of(core, from)))
                );
                log(core, Level::Info, from, format!("Сделка {deal}: {t}")).await;
                // Решение 236: затраты возврата — в итог сделки (cash_return_state::set).
                return super::cash_return_came::came(core, deal, (spot, &to), sent, &r, &t).await;
            }
            Err(e) => {
                if !fail(core, deal, amount, (spot, &to), n, &e).await {
                    return;
                }
            }
        }
    }
}
