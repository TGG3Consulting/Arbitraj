//! Файл: core/sell_unsent.rs
//! Что делает: продажа не прошла (sell.rs) — повторить её самому или поставить алерт человеку. Повтор — только если
//! продажа не ушла в сеть (денег и газа не стоила) или её исход известен (решение 229), и это не кнопка человека
//! (кроме отказа до отправки — решение 229); общий предел — stuck.unsent_retries_max раз на сделку
//! (Deal.unsent_retries); исчерпан — журнал Error и алерт человеку с кнопками («Продать сейчас», «Беру на себя»,
//! «Продано вручную» — manual.rs, решение 100); у цепочки решения 229 — сначала продажа здесь по порогу
//! (relay_here.rs, решение 220). Всё остальное (ушедшая в сеть и не исполненная продажа без подтверждённой отмены,
//! nonce, нет связи) — как раньше, алерт человеку. Решение 671: кроме отката в блоке — он тоже повторяется (ниже).
//! Решение 293 (ревью): продажа отклонена биржей (OrderRejected) и ушла человеку, stuck.reject_route_pause = да —
//! пауза одного направления сделки (монета, площадка покупки, площадка продажи) на signal.route_cooldown_s, только в
//! памяти (route_pause.rs after_reject). Не задана или «нет» — как раньше.
//! Кто вызывает: sell.rs.
//! От чего зависит: op_error.rs, deal.rs, stuck.rs, manual.rs, trade_ops.rs, ledger.rs, deps.rs, relay_here.rs,
//! remain_fact.rs, relay.rs (possible, run_as — решение 683).
//! Настройки: stuck.reject_route_pause и signal.route_cooldown_s (через route_pause.rs, решение 293); stuck.unsent_retries_max (решение 110), stuck.reject_retry_pause_ms (решение 154); через relay_here.rs —
//! stuck.relay_max_loss_pct, stuck.no_quote_wait_ms (решение 229).
//!
//! Когда повтор:
//! - решение 182: продажа на бирже не исполнилась совсем (OrderNotFilled, монеты на месте) — сразу в режим застрявшей
//!   монеты (свежий стакан); покупки — без изменений (правило «не исполнился — отменяем»);
//! - решение 110: отказ ДО отправки (цена сборки хуже допустимой, лимит или очередь запросов, нет маршрута, данные
//!   устарели, налоги не проверены, откат при пробном вызове — OpError::retry_safe) — сразу в режим застрявшей монеты;
//! - решение 154 (живой случай 04.11, ASTER: «Ни один канал не принял транзакцию», 4 минуты до кнопки человека): все
//!   каналы отправки ответили отказом, и адаптер своим узлом проверил, что транзакции нет ни в блоке, ни в пуле
//!   (OpError::rejected_unsent) — пауза stuck.reject_retry_pause_ms, затем режим застрявшей монеты;
//! - решение 229 (Тигран 08.11: «риска нет: исход известен, деньги на месте»; живой случай JCT 08.11): (1) продажа DEX
//!   не попала в блок за send.max_wait_blocks, а nonce занят нашей отменой в блоке (OpError::cancel_confirmed —
//!   исходная транзакция уже не исполнится) — сразу режим застрявшей монеты; отмена не подтверждена или исход
//!   неизвестен — как раньше, человеку; (2) кнопка человека с отказом ДО отправки (retry_safe: проба откатилась, нет
//!   маршрута …) — тоже повтор, а не сразу человеку (прочие сбои кнопки — как раньше, алерт). Счётчик — тот же. Цепочка,
//!   (Deal.unsent_here — метка случая 229 для хронологии) при исчерпании — один раз продажа здесь по порогу
//!   stuck.relay_max_loss_pct (relay_here::sell_here, решение 220) после сверки остатка с фактом (решение 222); не
//!   вышло — алерт, как раньше. Тигран 08.11: продажа здесь по порогу при исчерпании — у любой цепочки повторов
//!   (110, 154, 182, 229), не только у начатой случаем 229.
//! - решение 235 (Тигран 08.11): повтор продажи кнопки человека — не через режим застрявшей монеты, а снова продажа по
//!   рынку кнопкой (manual_sell.rs: без порогов убытка и «выгодно»); исчерпание — алерт с точной причиной (Exhausted),
//!   продажи здесь по порогу у кнопки нет.
//! - решение 671 (владелец 25.12.2026 на вопрос «Разрешаете боту самому повторять продажу после отката в блоке?» — «Да.»):
//!   продажа DEX вошла в блок и откатилась (OpError::reverted: квитанция, status 0) — после строгой сверки остатка (strict)
//!   сразу режим застрявшей монеты; счётчик и предел — те же, дальше Here и алерт. Только автоматика: откат продажи кнопкой —
//!   человеку, как раньше. Повторы выключены (0 / не заданы) — тоже человеку. Газ отката уже в затратах сделки (sell.rs
//!   deal_gas::charge). Перед новой отправкой адаптер пробует обмен на свежем блоке: откат из-за самой монеты виден там, без газа.
//!
//! Решение 683 (владелец 26.12.2026: «делаем»): повторы исчерпаны, а последняя ошибка — «биржа сняла продажу диапазоном
//! исполнения, исполнено 0» (OpError::out_of_range) — перед продажей здесь один раз сравниваются другие площадки: «Перегон» без
//! ветки «здесь выгодно — цели не ищем» (relay::run_as, false: второй, кто его так зовёт, кроме причины GasReserve). Едем, только
//! если там с запасом лучше цены здесь и убыток не выше порога; нет — продажа здесь по порогу. Условия — away().
//!
//! Режим застрявшей монеты (stuck.rs) продаёт заново тем же порядком, что и первая продажа: новая котировка
//! (trade_ops::sell_value), новый запрос и новая транзакция с nonce, взятым заново (у адаптера).

use std::time::Duration;

use crate::settings::read::At;
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::Core;
use super::op_error::OpError;

/// Что делать с неудачной продажей.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retry {
    /// Повторить через режим застрявшей монеты после паузы (мс; 0 — без паузы, решение 110).
    Go { pause_ms: u64 },
    /// Повторы исчерпаны: было `max` повторов (stuck.unsent_retries_max) — алерт.
    Exhausted { max: u32 },
    /// Решение 229 (Тигран 08.11 — для любой цепочки): повторы исчерпаны (было `max`) — продажа здесь по порогу
    /// (relay_here.rs).
    Here { max: u32 },
    /// Повтор был бы безопасен, но не настроен — причина (какая настройка не задана); алерт.
    Off(String),
    /// Повтор не положен (ушла в сеть, исход под вопросом, кнопка человека) — алерт как раньше.
    No,
}

/// Решает, повторять ли продажу. Принимает: ядро, сделку, ошибку продажи, причину продажи (кнопка человека —
/// sell::BUTTON — повторяется только при отказе до отправки, решения 110 и 229). Возвращает: Retry. Ошибок нет.
pub fn decide(core: &Core, deal: &Deal, e: &OpError, why: &str) -> Retry {
    if why == super::sell::BUTTON && !e.retry_safe() {
        return Retry::No;
    }
    let pause_ms = if e.retry_safe()
        || not_filled_cex(core, deal, e)
        || e.cancel_confirmed()
        || e.not_included_free()
        || (e.reverted() && unsent_max(core) > 0)
    {
        0
    } else if e.rejected_unsent() {
        match setting(core, "stuck.reject_retry_pause_ms") {
            Some(ms) => ms,
            None => {
                return Retry::Off(
                    "повтор продажи после отказа всех каналов не настроен: не задана stuck.reject_retry_pause_ms (решение 154)"
                        .into(),
                );
            }
        }
    } else {
        return Retry::No;
    };
    let max = unsent_max(core);
    if max == 0 {
        return Retry::Off(
            "повторы продажи, не ушедшей в сеть, выключены: stuck.unsent_retries_max не задан или 0".into(),
        );
    }
    if deal.unsent_retries >= max {
        // Решение 229: продажа здесь — один раз (here() поднимает счётчик выше предела), дальше — алерт. Тигран 08.11
        // («продают на месте по порогу убытка»): так у ЛЮБОЙ цепочки повторов (110, 154, 182, 229) — монеты на месте.
        // Решение 235 (Тигран 08.11: «процент минуса меня не волнует, когда я руками нажимаю»): кнопка человека порога
        // убытка не знает — исчерпание её повторов — алерт с точной причиной, без продажи здесь по порогу.
        if deal.unsent_retries == max && why != super::sell::BUTTON {
            return Retry::Here { max };
        }
        return Retry::Exhausted { max };
    }
    Retry::Go { pause_ms }
}

/// Что делает: решение 497 (Q5, Р12.6) — строгая сверка остатка перед повтором продажи, не вошедшей без отмены: баланс
/// площадки не прочитан, монеты нет (0 — бандл мог исполниться) или меньше учёта — человек; иначе повтор. Принимает:
/// ядро, сделку. Ошибки: Err(причина) — человек.
async fn strict(core: &Core, deal: &Deal) -> Result<(), String> {
    let acc = super::dex_account::of(core, deal).ok().flatten();
    let t = super::venue_ticker::ticker_on(core, deal.held_asset(), &deal.at);
    let free = super::limits::free_now(core, &deal.at, acc.as_ref(), &t)
        .await
        .map_err(|e| format!("строгая сверка: баланс не прочитан ({e}) — проверьте вручную"))?;
    if free <= rust_decimal::Decimal::ZERO {
        return Err("строгая сверка: монеты на площадке нет — продажа могла исполниться, проверьте вручную".into());
    }
    if free < deal.qty {
        return Err(format!("строгая сверка: на площадке {free} меньше учёта {} — проверьте вручную", deal.qty));
    }
    Ok(())
}

/// Решение 229: случай, с которого цепочка повторов при исчерпании идёт в продажу здесь по порогу — отмена
/// подтверждена (cancel_confirmed) или отказ до отправки после кнопки человека. Принимает: ошибку, причину продажи.
/// Ошибок нет.
pub fn case_229(e: &OpError, why: &str) -> bool {
    e.cancel_confirmed() || (why == super::sell::BUTTON && e.retry_safe())
}

/// Решение 182 (Тигран, 05.11.2026, живой случай GENIUS bsc_dex → gate): продажа на бирже не исполнилась совсем
/// (OrderNotFilled: ордер IOC/FOK по худшей цене снят биржей, монеты на месте, денег не стоило) — монета уже на бирже,
/// бросить её нельзя: повтор через режим застрявшей монеты (свежий стакан, порог убытка застрявшей монеты), как отказ до
/// отправки. Только биржа (у DEX отказ свопа — свои коды). Покупки сюда не ходят — у них прежнее правило «не
/// исполнился — отменяем, не пробуем». Ошибок нет.
fn not_filled_cex(core: &Core, deal: &Deal, e: &OpError) -> bool {
    !e.sent
        && e.code == Some(crate::gateway::errors::ErrorCode::OrderNotFilled)
        && matches!(
            super::trade_ops::kind(core, &deal.at),
            Ok(crate::gateway::contract::VenueKind::Cex)
        )
}

/// Повтор: счётчик сделки, запись в хронологию и журнал, пауза, затем режим застрявшей монеты (новая котировка и
/// новая транзакция — stuck.rs → sell.rs). Принимает: ядро, сделку, ошибку, причину продажи (решение 229 — метка
/// цепочки Deal.unsent_here), паузу (мс). Ошибок нет.
pub async fn retry(core: &Core, mut deal: Deal, e: &OpError, why: &str, pause_ms: u64) {
    // Решение 497 Q4: повтор после отказа предпроверки уходит только по котировке с другой худшей ценой; пока её нет —
    // ждём тиков монеты (существующие тики ядра), счётчик не растёт.
    if let Some(refused) = deal.refused_worst.take()
        && !super::sell_fresh::wait_new_worst(core, &deal, refused).await
    {
        return;
    }
    // Решение 497 (Q5): не вошла и nonce не занят без отмены — строгая сверка остатка до повтора; решение 671 — и после отката.
    if (e.not_included_free() || e.reverted())
        && let Err(why_not) = strict(core, &deal).await
    {
        let off = format!("{e} — {why_not}");
        return alert(core, deal, e, &Retry::Off(off)).await;
    }
    deal.unsent_retries += 1;
    deal.unsent_here |= case_229(e, why);
    let max = unsent_max(core);
    let wait = if pause_ms > 0 {
        format!("через {pause_ms} мс ")
    } else {
        String::new()
    };
    // Решение 229: ушла в сеть, но не попала в блок и отменена — «не ушла в сеть» было бы неправдой.
    let what = if e.cancel_confirmed() {
        "продажа не попала в блок, nonce занят отменой (исход известен)"
    } else if e.reverted() {
        "продажа откатилась в блоке, газ сгорел (решение 671)"
    } else {
        "продажа не ушла в сеть"
    };
    let text = format!(
        "{what}: {e} — повтор {wait}через режим застрявшей монеты ({}/{max})",
        deal.unsent_retries
    );
    deal.note(text.clone());
    super::ledger::save(core, &deal).await;
    core.inner
        .deps
        .log(
            Level::Warn,
            "core.sell_unsent_retry",
            Some(&deal.at.0),
            format!("{}: {text}", deal.id),
            None,
        )
        .await;
    if pause_ms > 0 {
        tokio::time::sleep(Duration::from_millis(pause_ms)).await;
    }
    // Решение 220: причина входа — «не ушла в сеть» или «ордер не исполнился» (решение 182).
    let why = if e.reverted() {
        super::stuck_reason::StuckReason::NotFilled(format!("продажа откатилась в блоке, газ сгорел: {e}"))
    } else {
        super::stuck_reason::StuckReason::of_sell(e)
    };
    Box::pin(super::stuck::handle(core, deal, why)).await
}

/// Решение 683: последнюю попытку предваряет сравнение площадок — продажа снята диапазоном исполнения биржи, «Перегон» отсюда
/// возможен (relay::possible) и порог убытка задан (без него цели по убытку не отсеиваются). Принимает: ядро, сделку, ошибку. Ошибок нет.
fn away(core: &Core, deal: &Deal, e: &OpError) -> bool {
    let max = core.inner.deps.settings.decimal(super::relay_here::SETTING, At::default());
    e.out_of_range && max.is_ok() && super::relay::possible(core, deal)
}

/// Решение 229: повторы цепочки исчерпаны — сверка остатка с фактом (решение 222), затем продажа здесь по порогу
/// stuck.relay_max_loss_pct (relay_here::sell_here: не выше — по рынку, выше / не задан / нет котировки — алерт).
/// Счётчик поднимается выше предела: следующий сбой — алерт (decide → Exhausted). Принимает: ядро, сделку, ошибку,
/// предел. Ошибок нет. Решение 683: снято диапазоном исполнения (away) — после сверки «Перегон» сравнивает площадки, один раз:
/// счётчик уже выше предела, следующий сбой на любой площадке — алерт.
pub async fn here(core: &Core, mut deal: Deal, e: &OpError, max: u32) {
    let away = away(core, &deal, e);
    deal.unsent_retries += 1;
    let next = if away {
        "цена вне диапазона исполнения биржи, один раз сравниваем другие площадки (решение 683)".to_string()
    } else {
        format!("продажа здесь по порогу {} (решение 229)", super::relay_here::SETTING)
    };
    let text = format!("продажа не прошла: {e} — повторы исчерпаны (stuck.unsent_retries_max = {max}), {next}");
    deal.note(text.clone());
    super::ledger::save(core, &deal).await;
    core.inner
        .deps
        .log(
            Level::Warn,
            "core.sell_unsent_here",
            Some(&deal.at.0),
            format!("{}: {text}", deal.id),
            None,
        )
        .await;
    if !Box::pin(super::remain_fact::reconcile(core, &mut deal)).await {
        return;
    }
    if away {
        // Количество и запреты после сверки могли измениться. Шаг меняется только здесь: до сверки он увёл бы непрочитанный баланс
        // сразу к человеку. Хронологию сохранит «Перегон» или продажа.
        if super::relay::possible(core, &deal) {
            deal.step = Step::Stuck;
            return Box::pin(super::relay::run_as(core, deal, false)).await;
        }
        deal.note("сравнить площадки нельзя: после сверки остатка перегон отсюда уже невозможен — продажа здесь по порогу (решение 683)");
    }
    let why = format!("повторы продажи исчерпаны ({max}): {e}");
    Box::pin(super::relay_here::sell_here(core, deal, &why)).await
}

/// Алерт человеку: причина (с пояснением, почему бот сам не повторил), убыток при продаже сейчас, кнопки (manual.rs).
/// Повторы исчерпаны — ещё запись Error в журнал. Принимает: ядро, сделку, ошибку, решение decide. Ошибок нет.
pub async fn alert(core: &Core, deal: Deal, e: &OpError, r: &Retry) {
    let why = match r {
        Retry::Exhausted { max } => {
            let what = if e.reverted() { "откатилась в блоке, газ сгорел; не исполнилась" } else { "не ушла в сеть" };
            let why = format!(
                "продажа не прошла: {e} — {what} {} раз подряд, повторы исчерпаны (stuck.unsent_retries_max = {max})",
                deal.unsent_retries + 1
            );
            core.inner
                .deps
                .log(
                    Level::Error,
                    "core.sell_unsent_exhausted",
                    Some(&deal.at.0),
                    format!("{}: {why}", deal.id),
                    None,
                )
                .await;
            why
        }
        Retry::Off(off) => format!("продажа не прошла: {e} — {off}"),
        Retry::No | Retry::Go { .. } | Retry::Here { .. } => format!("продажа не прошла: {e}"),
    };
    // Решение 293 (ревью): биржа отклонила продажу и stuck.reject_route_pause = да — пауза одного направления сделки
    // (route_pause.rs). Не задана или «нет» — как раньше: паузы нет, записей нет.
    super::route_pause::after_reject(core, &deal, e).await;
    // Хронологию пишет raise_alert («… — ждём решения человека»): своей строки здесь нет — без дубля (решение 154).
    let quote = super::trade_ops::deal_quote(core, &deal).await;
    let value = Box::pin(super::sell_turn_fresh::settled(core, &deal, quote)).await;
    let net = value.ok().map(|(x, _, _)| x);
    super::manual::raise_quoted(core, deal, net, why, Some(e.message.clone())).await;
}

/// Предел повторов продажи, не ушедшей в сеть (stuck.unsent_retries_max). Не задано — 0: без повторов, сразу алерт.
/// Решение 235: тот же предел у повторов кнопки (manual_sell.rs).
pub(super) fn unsent_max(core: &Core) -> u32 {
    setting(core, "stuck.unsent_retries_max")
        .map(|n| n.min(u32::MAX as u64) as u32)
        .unwrap_or(0)
}

/// Целая настройка общей области. Возвращает: None — не задана или не читается. Ошибок нет.
fn setting(core: &Core, name: &str) -> Option<u64> {
    core.inner.deps.settings.integer(name, At::default()).ok()
}
