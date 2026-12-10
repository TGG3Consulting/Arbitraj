//! Файл: core/settlement_cycle_gate.rs.
//! Что делает: решения прохода круга, когда автоматом круг дальше не пойдёт (вынесено из settlement_cycle.rs), —
//! сделка получает отметку settlement_stuck::FLAG, монета уходит в обычную продажу (settlement_stuck.rs):
//! - вывод монеты однозначно отклонён площадкой (запись шага в архиве попыток) — продажа здесь, как обычная сделка
//!   BSC «перевод не состоялся»;
//! - продажа круга на площадке продажи не исполнилась (ничего не продано, своей продажи в пути нет) — решение
//!   владельца 30.11.2026 «как на BSC»: продать, если выгодно, иначе режим застрявшей монеты, порог, алерт.
//!
//! Проверки выгодности после покупки нет (решение владельца 30.11.2026 «как на BSC»): монета после покупки всегда
//! выводится, решение — на площадке продажи.
//! - решение 506 (Тигран 07.12.2026, живая LINGO 20261207194356963LINGO: продажа круга срывалась сравнением свежей
//!   цены со снимком входа «Целевой ордер вышел за подтверждённую глубину или цену», монета уходила в «…s») — перед
//!   продажей круга решение ровно как BSC sell.rs sell_or_stuck_guarded: свежая котировка сделки
//!   (sell_turn_fresh::value), порог sell::profitable (итог ≥ 0, решение 47); невыгодно или нет котировки — отметка
//!   сразу, без повторов (обычная позиция и sell::sell_or_stuck — режим застрявшей монеты, StuckReason как BSC).
//!
//! - решение 515 (живая GLMR 09.12.2026): funding_refusal — допуск монеты на BingX в восстановление Spot/Funding по
//!   типу отказа последней попытки вывода (settlement_stuck.rs hand_off → withdraw_recovery.rs).
//!
//! Кто вызывает: settlement_cycle.rs (advance), settlement_stuck.rs (funding_refusal).
//! От чего зависит: settlement_effect.rs (refused_withdrawal), settlement_target.rs (settled), settlement_stuck.rs
//! (mark), settlement_cycle.rs (save), sell_turn_fresh.rs (value), sell.rs (profitable), stuck_reason.rs.
//! Настройки: нет.
use super::{deal::Deal, engine::Core, settlement_cycle::Mandate, types::Side};

/// Что делает: отметка и сохранение. Принимает: ядро, сделку, причину. Возвращает: причину (сбой записи — дописан).
/// Ошибок нет.
async fn marked(core: &Core, deal: &mut Deal, e: String) -> String {
    super::settlement_stuck::mark(deal, &e);
    match super::settlement_cycle::save(core, deal).await {
        Ok(()) => e,
        Err(w) => format!("{e}; отметка не сохранена: {w}"),
    }
}

/// Что делает: вывод монеты не состоялся. Площадка однозначно отказала (запись шага в архиве попыток,
/// settlement_withdrawal.rs) — решение 220: не повторяем, отметка. Принимает: ядро, сделку, поручение, текст отказа.
/// Возвращает: текст отказа (сбой записи — дописан). Ошибок нет.
pub(super) async fn move_failed(core: &Core, deal: &mut Deal, p: &Mandate, e: String) -> String {
    let (m, d) = (&p.market, &p.direction);
    let db = &core.inner.deps.db;
    let refused = super::settlement_effect::refused_withdrawal(
        db,
        m,
        &deal.id,
        &d.buy_on,
        &d.sell_on,
        Some(&p.wallet),
    );
    if !refused.await.unwrap_or(false) {
        return e;
    }
    marked(core, deal, e).await
}

/// Что делает: продажа круга на площадке продажи вернула ошибку. Своей продажи в пути нет (записи нет или попытка
/// закрыта, settlement_target.rs settled) — монета на месте, как на BSC: отметка, обычная продажа. Продажа в пути
/// (исход неизвестен) — без отметки, проход повторится. Принимает: ядро, сделку, поручение, текст отказа.
/// Возвращает: текст отказа. Ошибок нет.
pub(super) async fn sell_failed(core: &Core, deal: &mut Deal, p: &Mandate, e: String) -> String {
    let v = &p.direction.sell_on;
    let quiet =
        super::settlement_target::settled(core, &p.market, &deal.id, &p.wallet, v, Side::Sell);
    if !quiet.await.unwrap_or(false) {
        return e;
    }
    marked(core, deal, format!("продажа круга не состоялась: {e}")).await
}

/// Что делает: продажа круга исполнилась, но ничего не продано (IOC без исполнения, решение 182 — ордер не
/// исполнился) — как на BSC: отметка, обычная продажа монеты на месте. Принимает: ядро, сделку. Возвращает: причину.
/// Ошибок нет.
pub(super) async fn sell_empty(core: &Core, deal: &mut Deal) -> String {
    let why = "ордер продажи круга не исполнился (продано 0)".to_string();
    marked(core, deal, why).await
}

/// Что делает: решение 506 — выгодна ли продажа круга сейчас, как BSC (шапка). Принимает: ядро, сделку на площадке
/// продажи (deal.at, deal.qty — зачисленное). Возвращает: Ok — продавать; Err — причина, сделка отмечена (обычная
/// продажа монеты, settlement_stuck.rs). Ошибки: только эта причина.
pub(super) async fn sell_gate(core: &Core, deal: &mut Deal) -> Result<(), String> {
    use super::stuck_reason::StuckReason;
    let why = match super::sell_turn_fresh::value(core, deal).await {
        Ok((v, _)) if super::sell::profitable(deal, v) => return Ok(()),
        Ok((v, _)) => format!(
            "{} (итог {})",
            StuckReason::Unprofitable.title(),
            deal.result_if(v)
        ),
        Err(e) => StuckReason::NoQuote(e).text(),
    };
    Err(marked(core, deal, format!("продажа круга не состоялась: {why}")).await)
}

/// Ключ плана: решение 515 — допуск сделки к восстановлению Spot/Funding BingX (withdraw_recovery.rs): свой ID
/// попытки вывода, код отказа площадки на POST и отпечаток ключа счёта круга (accounts.cex). Ключ без префикса
/// `settlement_` — переходит в позицию id+«s» (settlement_rest::split) и читается после перезапуска.
pub(super) const RECOVERY: &str = "funding_recovery";

/// Что делает: решение 515 (живая GLMR 09.12.2026) — монета круга лежит на BingX, вывод не состоялся; допуск в
/// восстановление Spot/Funding — только по ТИПУ ошибки (WithdrawLocked / WithdrawRejected) последней закрытой попытки
/// вывода этого шага, записанному при отказе на сам POST (settlement_withdrawal.rs last_refusal, поле unsent_code).
/// Текст причины не сравнивается. Допущена — в план пишется RECOVERY (попытка, код, подписант); сохраняет вызывающий.
/// Принимает: ядро, сделку круга, поручение. Возвращает: true — восстановление, false — обычная продажа здесь.
/// Ошибки: журнал шагов не прочитан (SQLite) — вызывающий не двигает средства и показывает причину ожидания.
pub(super) async fn funding_refusal(
    core: &Core,
    deal: &mut Deal,
    p: &Mandate,
) -> Result<bool, String> {
    use crate::gateway::errors::ErrorCode;
    let d = &p.direction;
    if deal.at.0 != "bingx" || deal.at != d.buy_on || !deal.transfers.is_empty() {
        return Ok(false);
    }
    let db = &core.inner.deps.db;
    let last = super::settlement_effect::last_refusal(
        db,
        &p.market,
        &deal.id,
        &d.buy_on,
        &d.sell_on,
        Some(&p.wallet),
    );
    let Some((attempt, Some(code))) = last.await.map_err(|e| e.message)? else {
        return Ok(false);
    };
    if !matches!(code, ErrorCode::WithdrawLocked | ErrorCode::WithdrawRejected) {
        return Ok(false);
    }
    let signer = serde_json::to_value(&p.accounts).map_err(|e| e.to_string())?["cex"].clone();
    deal.plan[RECOVERY] = serde_json::json!({ "attempt": attempt, "code": code, "signer": signer });
    Ok(true)
}
