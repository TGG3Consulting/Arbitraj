//! Файл: core/settlement_stuck.rs.
//! Что делает: сделка денежного круга Base, которая не может продвинуться, не висит молча (живые GPS, KOR, MOEW
//! 29.11.2026: часами в «Перевод»/«Продажа» без экрана «Ручное управление», без Telegram). Базовое поведение, без
//! выключателя:
//! 1) монета куплена и лежит на площадке покупки, живого вывода нет (не было или площадка однозначно отказала —
//!    архив попыток settlement_withdrawal.rs refused) — как обычная сделка BSC «перевод не состоялся» (executor.rs →
//!    relay_here::transfer_failed): монета выделяется в обычную позицию id+«s» (settlement_rest::split, вся купленная
//!    монета, вложенное и затраты целиком), круг закрывается с итогом 0, позиция продаётся здесь по общим правилам
//!    (итог ≥ 0 — продажа, иначе порог stuck.relay_max_loss_pct, иначе алерт с кнопками «Продать сейчас», «Продать и
//!    перегнать», «Беру на себя»; монет нет — остановка). Сразу — если проход сам отметил безнадёжность (FLAG: выход
//!    после покупки невыгоден; вывод отказан площадкой), иначе — когда повторы usdt.return_* исчерпаны или не заданы;
//! 2) любое другое состояние (вывод в пути или с неизвестным исходом, сверка денежной ноги не сошлась) после исчерпания
//!    повторов — правило арбитра 29.11.2026: ждать без предела с заметкой (строка журнала на проход, одно извещение
//!    Telegram risk.stop, строка хронологии); повтор не задан — остановка Step::Halted с причиной (экран «Ручное
//!    управление», остановленные, решение 100; Telegram deal_closed), исполнитель её больше не ведёт, после
//!    перезапуска settlement_resume её не возобновляет (не открыта).
//!
//! Кто вызывает: settlement_run.rs (follow — отказ прохода), settlement_cycle.rs (mark — проход отметил безнадёжность).
//! От чего зависит: settlement_rest.rs (split), settlement_effect.rs (previous_withdrawal), relay_here.rs, ledger.rs.
//! Настройки: нет своих (повторы — usdt.return_retry_s / usdt.return_retries_max у вызывающего; продажа здесь —
//! stuck.relay_max_loss_pct, stuck.no_quote_wait_ms — как у BSC).
use super::{
    deal::{Deal, Step},
    engine::{Core, lk},
    settlement_cycle::Mandate,
};

/// Ключ плана круга: проход отметил, что автоматом круг дальше не пойдёт (причина — строкой).
pub(super) const FLAG: &str = "settlement_stuck";

/// Что делает: отметка безнадёжного прохода (сохраняет вызывающий). Принимает: сделку, причину. Ошибок нет.
pub(super) fn mark(deal: &mut Deal, why: &str) {
    deal.plan[FLAG] = serde_json::Value::String(why.to_owned());
}

/// Что делает: монета круга куплена и лежит на площадке покупки, а живого вывода монеты нет (запись шага вывода
/// отсутствует: не отправлялся или однозначный отказ закрыт в архив). Принимает: ядро, сделку, поручение.
/// Возвращает: true — так. Ошибки: чтение журнала шагов.
async fn coin_at_buy(core: &Core, deal: &Deal, p: &Mandate) -> Result<bool, String> {
    let d = &p.direction;
    if deal.step != Step::Transfer
        || deal.at != d.buy_on
        || deal.qty <= rust_decimal::Decimal::ZERO
        || !deal.transfers.is_empty()
    {
        return Ok(false);
    }
    let live = super::settlement_effect::previous_withdrawal(
        &core.inner.deps.db,
        &p.market,
        &deal.id,
        &d.buy_on,
        &d.sell_on,
        Some(&p.wallet),
    )
    .await
    .map_err(|e| e.message)?;
    Ok(live.is_none())
}

/// Что делает: решает судьбу сделки после отказа прохода (шапка). Принимает: ядро, сделку, поручение, причину отказа,
/// исчерпаны ли повторы, можно ли ждать дальше (задан повтор usdt.return_retry_s > 0 — вызывающий спит по нему).
/// Возвращает: true — сделка передана (позиция застрявшей монеты или остановка), исполнитель круга заканчивает;
/// false — повторять дальше. Правило арбитра 29.11.2026: исход неизвестен (вывод в пути, сверка не сошлась) — ждать без
/// предела с заметкой (строка журнала на каждый проход и одно извещение Telegram), а не останавливать. Ошибок нет.
pub(super) async fn take(
    core: &Core,
    deal: &mut Deal,
    p: &Mandate,
    reason: &str,
    (exhausted, can_wait): (bool, bool),
) -> bool {
    let marked = deal.plan.get(FLAG).is_some();
    if !marked && !exhausted {
        return false;
    }
    let clean = coin_at_buy(core, deal, p).await;
    if let Ok(true) = clean {
        hand_off(core, deal, reason).await;
        return true;
    }
    if !exhausted {
        return false;
    }
    let reason = match clean {
        Err(e) => format!("{reason}; журнал шагов не прочитан: {e}"),
        Ok(_) => reason.to_owned(),
    };
    if !can_wait {
        // Повтора нет — ждать не по чему (настройка не задана): остановка с причиной, решает человек.
        halt(core, deal, &reason).await;
        return true;
    }
    wait_note(core, deal, p, &reason).await;
    false
}

/// Ключ плана: извещение «ждём» уже отправлено (одно на сделку).
const TOLD: &str = "settlement_wait_told";

/// Что делает: заметка ожидания — строка журнала core.settlement_pending на каждый проход, первый раз — извещение
/// Telegram (risk.stop) с причиной и строка хронологии. Принимает: ядро, сделку, поручение, причину. Ошибок нет.
async fn wait_note(core: &Core, deal: &mut Deal, p: &Mandate, reason: &str) {
    let text = format!(
        "{}: денежный круг ждёт ({reason}) — повторы исчерпаны, исход шага неизвестен; ждём дальше",
        deal.id
    );
    let deps = &core.inner.deps;
    let venue = Some(p.market.cex.0.as_str());
    deps.log(
        crate::storage::journal::Level::Warn,
        "core.settlement_pending",
        venue,
        &text,
        None,
    )
    .await;
    if deal.plan.get(TOLD).is_some() {
        return;
    }
    deal.plan[TOLD] = serde_json::Value::Bool(true);
    deal.note(text.clone());
    let _ = super::settlement_cycle::save(core, deal).await;
    deps.notify("risk.stop", venue, &text).await;
}

/// Что делает: остановка с причиной (п. 2 шапки). Принимает: ядро, сделку, причину. Ошибок нет.
async fn halt(core: &Core, deal: &mut Deal, reason: &str) {
    let why = format!(
        "денежный круг не продвигается: {reason} — автоматом не продолжить, решает человек (Ручное управление)"
    );
    super::ledger::finish(core, deal, Step::Halted, &why).await;
}

/// Что делает: монета на площадке покупки — в обычную позицию и продажа здесь (п. 1 шапки). Позиция уже есть
/// (повтор после перезапуска) — не дублируется; продаётся, только если она на шаге «продажа» (после перезапуска
/// обычная позиция — «прервана перезапуском», она уже на экране). Принимает: ядро, сделку круга, причину. Ошибок нет:
/// не выделилась — остановка с причиной.
async fn hand_off(core: &Core, deal: &mut Deal, reason: &str) {
    let bought = deal.qty;
    let cause = "после покупки (вывод не состоялся)";
    if let Err(e) = super::settlement_rest::split(core, deal, bought, cause).await {
        return halt(core, deal, &format!("{reason}; позиция не выделена: {e}")).await;
    }
    let id = format!("{}s", deal.id);
    let why = format!(
        "{reason} — купленная монета передана в продажу застрявшей монеты (сделка {id}), как обычная сделка BSC"
    );
    super::ledger::finish(core, deal, Step::Closed, &why).await;
    let child = lk(&core.inner.deals)
        .get(&id)
        .filter(|c| c.step == Step::Selling)
        .cloned();
    let Some(child) = child else { return };
    let text = format!("перевод не состоялся: {reason}");
    // Новая задача не наследует task_local круга (как settlement_rest::run); замок монеты держит вызывающий.
    let c = core.clone();
    let job =
        tokio::spawn(async move { super::relay_here::transfer_failed(&c, child, &text).await });
    if let Err(e) = job.await {
        core.inner
            .deps
            .log(
                crate::storage::journal::Level::Error,
                "core.settlement_pending",
                Some(&deal.at.0),
                format!("{}: продажа позиции {id} прервана: {e}", deal.id),
                None,
            )
            .await;
    }
}
