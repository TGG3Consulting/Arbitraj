//! Файл: core/withdraw_recovery/text.rs
//! Что делает: текст карточки сверки после отказа вывода (решение 695). Экран показывает 160 знаков причины (notify/reason.rs), поэтому числа —
//! первыми, ID сделок — последними, а ответа биржи в тексте нет: он в хронологии сделки и в журнале. Числа точные: правило отказывает и
//! из-за одного шага, а округлённые «нужно» и «свободно» совпали бы. Нули «заморожено» не пишутся — место.
//! Кто вызывает: withdraw_recovery.rs (start), withdraw_recovery/pass.rs. От чего зависит: notify/human.rs, proof.rs. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::deal::Deal;
use crate::notify::human as hu;

use super::proof::Facts;

/// Начало: чей вывод и сколько нужно.
fn head(deal: &Deal) -> String {
    format!(
        "Вывод с {} отклонён. Нужно {} {}",
        hu::venue(&deal.at.0),
        deal.qty.normalize(),
        deal.held_asset().ticker
    )
}

/// До первого чтения. Принимает: сделку. Ошибок нет.
pub(super) fn first(deal: &Deal) -> String {
    format!("{}. Читаем Spot и Funding", head(deal))
}

/// Счета не прочитаны. Принимает: сделку. Ошибок нет.
pub(super) fn unread(deal: &Deal) -> String {
    format!("{}. Баланс Spot и Funding не прочитан", head(deal))
}

/// Остаток счёта: свободно и, если есть, заморожено.
fn account(name: &str, free: Decimal, locked: Decimal) -> String {
    let frozen = if locked.is_zero() { String::new() } else { format!(", заморожено {}", locked.normalize()) };
    format!("{name} {}{frozen}", free.normalize())
}

/// После чтения: сколько где есть. Принимает: сделку, факты, пробовали ли уже перевод Funding → Spot, который всё ещё нужен. Ошибок нет.
pub(super) fn card(deal: &Deal, f: &Facts, moved: bool) -> String {
    let m = &f.money;
    let short = f.short();
    let lack = if short > Decimal::ZERO { format!(", не хватает {}", short.normalize()) } else { String::new() };
    let mut t = format!(
        "{}{lack}. {}; {}; у других сделок {}",
        head(deal),
        account("Spot", m.spot, m.spot_locked),
        account("Funding", m.funding, m.funding_locked),
        (f.others + f.leaving).normalize()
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
