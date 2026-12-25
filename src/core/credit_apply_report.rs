//! Файл: core/credit_apply_report.rs
//! Что делает: решение 660 (вынесено из credit_apply.rs) — отчёт о решённой доле ПОСЛЕ снятия замка счёта: доля 0 —
//! алерт человеку (credit_alert::zero); иначе строка core.credit_fact, запись замера удержания в базу и уведомление
//! deal.credit_hold — фоном: сделка не ждёт ни журнала, ни базы, ни Telegram (Тигран 16.11).
//! Кто вызывает: credit_visible.rs (settle), credit_recover_try.rs, remain_fact.rs (apply_fact).
//! От чего зависит: credit_alert.rs, deposit_hold.rs, remain_others.rs, deps.rs.
//! Настройки: нет.

use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::Core;
use super::remain_others::Others;

/// Что рассказать о решении доли (credit_apply::decide).
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// Текст с цифрами (credit_text.rs).
    pub text: String,
    /// Доля 0: монет для сделки на счёте нет, в учёте ничего не подтверждено.
    pub zero: bool,
    /// Замер удержания обновлён в памяти — записать в базу.
    pub hold: bool,
    /// Уведомление «биржа зачислила меньше»; None — удержания нет.
    pub tg: Option<String>,
}

/// Что делает: отчёт (шапка). Принимает: ядро, сделку, учёт других, отчёт. Возвращает: true — вести дальше с долей;
/// false — доля 0, алерт человеку. Ошибок нет.
pub async fn report(core: &Core, deal: &Deal, o: &Others, r: Report) -> bool {
    if r.zero {
        return Box::pin(super::credit_alert::zero(core, deal, o, r.text)).await;
    }
    let (c, v, a) = (core.clone(), deal.at.clone(), deal.held_asset().clone());
    tokio::spawn(async move {
        let deps = &c.inner.deps;
        let lvl = if r.tg.is_some() {
            Level::Warn
        } else {
            Level::Info
        };
        deps.log(lvl, "core.credit_fact", Some(&v.0), &r.text, None)
            .await;
        if r.hold {
            super::deposit_hold::save(&c, &v, &a).await;
        }
        if let Some(tg) = r.tg {
            deps.notify("deal.credit_hold", Some(&v.0), &tg).await;
        }
    });
    true
}
