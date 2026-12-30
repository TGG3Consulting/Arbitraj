//! Файл: core/withdraw_refused.rs
//! Что делает: решение 227 (дополнение, Тигран) — метка в сделке «вывод с площадки X отклонён». Живой случай: перегон
//! монеты с Bitget на DEX → Bitget отказал в выводе (WithdrawRejected, адресная книга) → продажа на месте частично →
//! остаток снова в застрявшую монету → «Перегон» снова выбирал вывод с Bitget → заведомый отказ. Теперь: вывод сделки
//! (перевод сделки или перегон) отказан площадкой с кодом WithdrawRejected / InvalidAddress / WithdrawLocked —
//! площадка-источник записывается в сделку (Deal.withdraw_refused, serde default); «Перегон» (relay.rs) перегона,
//! требующего вывода с этой площадки, не выбирает — сразу продажа на месте по порогу (relay_here.rs).
//! Решение 695: предел «второй вывод после сверки — последний» — только у автоматики и хранится отдельно (Deal.withdraw_spent): разовый сбой —
//! не отказ площадки, и человек из-за него «Продать и перегнать» и продажу по запросу цены не теряет.
//! - refused — можно ли выводить автоматике: отказ площадки или исчерпанный предел;
//! - by_venue — только отказ площадки: для кнопок человека.
//!
//! Кто вызывает: relay.rs (отказ вывода перегона и проверка перед перегоном), executor.rs (отказ вывода сделки), manual_relay.rs (отказ
//! вывода), manual_relay_targets.rs (by_venue).
//! От чего зависит: deal.rs, op_error.rs, gateway/errors.rs (коды), trade_ops.rs (вид площадки: у DEX метки нет).
//! Настройки: нет.

use crate::core::types::VenueId;
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::ErrorCode;

use super::deal::Deal;
use super::engine::Core;
use super::op_error::OpError;

/// Отказ вывода, после которого вывод с этой площадки в сделке больше не пробуем: WithdrawRejected, InvalidAddress,
/// WithdrawLocked (повторы WithdrawLocked уже сделаны в transfers.rs, решение 166), AccountRestricted (решение 253,
/// дополнение t82 — проблема аккаунта), WithdrawLimit (дополнение t85 — лимит вывода аккаунта). Принимает: код ошибки.
/// Ошибок нет.
pub fn refusal(code: Option<ErrorCode>) -> bool {
    code.is_some_and(crate::gateway::rules::withdraw_refusal)
}

/// Записывает площадку-источник в сделку, если вывод отказан кодом из refusal. Принимает: сделку, площадку вывода,
/// ошибку вывода. Возвращает: true — метка поставлена (новая или уже была). Ошибок нет.
pub fn mark(deal: &mut Deal, from: &VenueId, e: &OpError) -> bool {
    if !refusal(e.code) {
        return false;
    }
    if !deal.withdraw_refused.contains(from) {
        deal.withdraw_refused.push(from.clone());
        deal.note(format!(
            "Вывод с {} отклонён площадкой ({e}) — перегон с неё в этой сделке больше не выбирается (решение 227)",
            from.0
        ));
    }
    true
}

/// Ревью 08.11: как mark, но не для DEX — откат перевода из кошелька (газ, баланс) приходит тем же кодом
/// WithdrawRejected, а это разовый сбой, не отказ площадки: перегон с DEX в сделке не запрещается. Вид площадки не
/// известен — метка ставится (как у биржи). Принимает: ядро, сделку, площадку вывода, ошибку. Возвращает: как mark.
/// Ошибок нет.
pub fn mark_at(core: &Core, deal: &mut Deal, from: &VenueId, e: &OpError) -> bool {
    if super::trade_ops::kind(core, from).ok() == Some(VenueKind::Dex) {
        return false;
    }
    // Решение 695: вторая попытка вывода после сверки не состоялась не по отказу площадки — третьей автоматом нет, и у остатка после
    // продажи тоже. Сбой вывода кнопкой считается так же: иначе автоматика добавила бы к нему свой.
    if deal.withdraw_retried && deal.transfers.is_empty() && !refusal(e.code) && !refused(deal, from) {
        deal.withdraw_spent = true;
        deal.note(format!("Повторный вывод с {} не состоялся ({e}) — автоматом ещё одного не будет (решение 695)", from.0));
        return true;
    }
    mark(deal, from, e)
}

/// Закрыт ли вывод с площадки для автоматики: она отказала в этой сделке, или предел решения 695 исчерпан (он — про площадку покупки, пока
/// монеты с неё не уехали). Принимает: сделку, площадку. Ошибок нет.
pub fn refused(deal: &Deal, v: &VenueId) -> bool {
    by_venue(deal, v) || (deal.withdraw_spent && deal.transfers.is_empty() && deal.at == *v)
}

/// Отказывала ли сама площадка в выводе в этой сделке — для кнопок человека. Принимает: сделку, площадку. Ошибок нет.
pub fn by_venue(deal: &Deal, v: &VenueId) -> bool {
    deal.withdraw_refused.contains(v)
}
