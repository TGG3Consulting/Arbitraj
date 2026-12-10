//! Файл: core/settlement_rest.rs.
//! Что делает: продаваемый остаток монеты сделки денежного круга Base (частичный IOC продажи круга) — как остаток
//! после частичной продажи у BSC (sell.rs → sell_next::stuck, StuckReason::Partial). Круг закрывается итогом, а
//! остаток выделяется в отдельную обычную сделку (id круга + «s», без settlement_cycle в плане): монета, площадка,
//! кошелёк DEX — те же, вложенное, затраты и статьи затрат — долей остатка от купленного. Её продаёт режим застрявшей
//! монеты BSC в отдельной задаче — вне областей круга (quote_stage::settlement_if, подписи и доказательства круга);
//! вызывающий ждёт её конца и всё это время держит замок монеты, как исполнитель BSC. Решение арбитра 28.11.2026
//! (вариант «б»). После перезапуска позиция — обычная открытая сделка: ledger_load ставит её «прервана перезапуском»,
//! как застрявшую монету BSC. После закрытия позиции выручка возвращается на биржу покупки круга, как у BSC
//! (usdt_return_deal.rs; Тигран 07.12.2026, уточнение решения 493); деньги самого круга остаются на своих счетах.
//! Кто вызывает: settlement_close.rs (split), settlement_run.rs (run — после закрытия круга), settlement_stuck.rs (split —
//! монета круга не может продвинуться).
//! От чего зависит: ledger.rs, deal_book.rs (share), sell_next.rs, sell_loop.rs (hop), stuck_reason.rs.
//! Настройки: режим застрявшей монеты — stuck.* (как у BSC).
use super::{
    deal::{Deal, Step},
    engine::{Core, lk},
};
use rust_decimal::Decimal;

/// Ключ плана позиции: id сделки круга, из которой она выделена.
pub(super) const OF: &str = "settlement_rest_of";
/// Ключ плана сделки круга: id выделенной позиции.
pub(super) const CHILD: &str = "settlement_rest";

/// Что делает: выделяет остаток deal.qty в позицию застрявшей монеты (повтор прохода после перезапуска позицию не
/// дублирует — id постоянный), у круга количество 0, вложенное и затраты — без доли остатка, строка в хронологию.
/// Принимает: ядро, сделку круга, купленное количество (база доли), откуда остаток (строка хронологии позиции, например
/// «после частичной продажи»). Ошибки: купленное не положительно или меньше остатка.
pub(super) async fn split(
    core: &Core,
    deal: &mut Deal,
    bought: Decimal,
    cause: &str,
) -> Result<(), String> {
    let rest = deal.qty;
    if bought <= Decimal::ZERO || rest > bought {
        return Err(format!(
            "Остаток {rest} не соотносится с купленным {bought}; требуется сверка"
        ));
    }
    let share = rest / bought;
    let id = format!("{}s", deal.id);
    let mut plan = deal.plan.clone();
    if let Some(p) = plan.as_object_mut() {
        p.retain(|k, _| !k.starts_with("settlement_"));
        p.insert(OF.into(), serde_json::Value::String(deal.id.clone()));
    }
    let mut c = Deal::new(id.clone(), deal.direction.clone(), plan, Decimal::ZERO);
    c.at = deal.at.clone();
    c.dex_account = deal.dex_account.clone();
    c.decided_at = deal.decided_at;
    c.qty = rest;
    c.invested = deal.invested * share;
    // План позиции — доля плана круга (было: 0 — карточка позиции «план +0.00», живой LINGOs 07.12.2026).
    c.plan_profit_usd = deal.plan_profit_usd * share;
    c.spent = deal.spent * share;
    c.cost_items = super::deal_book::share(&deal.cost_items, share);
    c.step = Step::Selling;
    c.note(format!(
        "Остаток {rest} {} на {} {cause} круга {} — продажа застрявшей монеты (как BSC)",
        deal.direction.asset.ticker, deal.at.0, deal.id
    ));
    // Позиция — в учёт до изменения круга: перезапуск между записями не теряет монеты (повтор прохода её найдёт).
    let exists = lk(&core.inner.deals).contains_key(&id);
    if !exists {
        super::ledger::save(core, &c).await;
    }
    // Вложенное и затраты проход пересчитывает заново из записей; статьи затрат — нет: доля снимается один раз.
    let first = deal.plan.get(CHILD).and_then(|v| v.as_str()) != Some(id.as_str());
    deal.invested -= c.invested;
    deal.spent -= c.spent;
    if first {
        deal.cost_items = super::deal_book::share(&deal.cost_items, Decimal::ONE - share);
        deal.plan_profit_usd -= c.plan_profit_usd;
    }
    deal.qty = Decimal::ZERO;
    deal.plan[CHILD] = serde_json::Value::String(id.clone());
    deal.note(format!(
        "остаток {rest} передан в продажу застрявшей монеты (сделка {id})"
    ));
    Ok(())
}

/// Что делает: решение 505 — сделка круга, вся монета которой передана в позицию id+«s» (выручки у круга нет), карточку
/// deal.closed не шлёт: её деньги и итог — в карточке позиции (живой LINGO 07.12.2026: две карточки «Сделка плюсовая» —
/// пустая круга и полная позиции). Частичная продажа (выручка у круга есть) — карточка круга остаётся.
/// Принимает: сделку. Возвращает: true — не слать. Ошибок нет.
pub(super) fn card_in_child(deal: &Deal) -> bool {
    deal.plan.get(CHILD).is_some() && deal.proceeds.is_zero()
}

/// Что делает: после закрытия круга запускает продажу выделенной позиции режимом застрявшей монеты BSC в отдельной
/// задаче (вне областей круга) и ждёт её конца. Позиции нет, она не на шаге «продажа» (например, остановлена после
/// перезапуска) — ничего. Принимает: ядро, закрытую сделку круга. Ошибок нет.
pub(super) async fn run(core: &Core, cycle: &Deal) {
    let Some(id) = cycle.plan.get(CHILD).and_then(|v| v.as_str()) else {
        return;
    };
    let child = lk(&core.inner.deals)
        .get(id)
        .filter(|d| d.step == Step::Selling)
        .cloned();
    let Some(child) = child else { return };
    let why = super::stuck_reason::StuckReason::Partial(child.qty);
    let job = super::sell_next::stuck(core, child, why, true);
    // Новая задача не наследует task_local круга (класс срочности переносит inherit, решение 502); замок монеты держит вызывающий на всё время ожидания.
    if let Err(e) = tokio::spawn(crate::gateway::urgency::inherit(super::sell_loop::hop(job))).await {
        core.inner
            .deps
            .log(
                crate::storage::journal::Level::Error,
                "core.settlement_pending",
                Some(&cycle.at.0),
                format!("{}: продажа остатка {id} прервана: {e}", cycle.id),
                None,
            )
            .await;
    }
}
