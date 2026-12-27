//! Файл: core/withdraw_recovery/text.rs
//! Что делает: текст карточки сверки после отказа вывода (решение 695). Экран показывает 160 знаков причины (notify/reason.rs), поэтому числа —
//! первыми, ID сделок — последними, а ответа биржи в тексте нет: он в хронологии сделки и в журнале.
//! Кто вызывает: withdraw_recovery.rs (start), withdraw_recovery/pass.rs. От чего зависит: notify/human.rs, proof.rs. Настройки: нет.

use crate::core::deal::Deal;
use crate::notify::human as hu;

use super::proof::Facts;

/// Начало: чей вывод и сколько нужно.
fn head(deal: &Deal) -> String {
    format!(
        "Вывод с {} отклонён. Нужно {} {}",
        hu::venue(&deal.at.0),
        hu::qty(deal.qty),
        deal.held_asset().ticker
    )
}

/// До первого чтения. Принимает: сделку. Ошибок нет.
pub(super) fn first(deal: &Deal) -> String {
    format!("{}. Читаем Spot и Funding", head(deal))
}

/// После чтения: сколько где есть. Принимает: сделку, факты, пробовали ли уже перевод Funding → Spot, который всё ещё нужен. Ошибок нет.
pub(super) fn card(deal: &Deal, f: &Facts, moved: bool) -> String {
    let m = &f.money;
    let mut t = format!(
        "{}. Spot: свободно {}, заморожено {}. Funding: свободно {}, заморожено {}. У других сделок {}",
        head(deal),
        hu::qty(m.spot),
        hu::qty(m.spot_locked),
        hu::qty(m.funding),
        hu::qty(m.funding_locked),
        hu::qty(f.others + f.leaving)
    );
    if deal.withdraw_closed.is_some() {
        t.push_str(". Дальше — продажа здесь");
    }
    if moved {
        t.push_str(". Перевод на Spot уже пробовали, повторит кнопка");
    }
    if !f.wait.is_empty() {
        t.push_str(&format!(". Ждём: {}", f.wait.join("; ")));
    }
    if !f.owners.is_empty() {
        t.push_str(&format!(". Сделки: {}", f.owners.join(", ")));
    }
    t
}
