//! Файл: core/deep_book_rule.rs
//! Что делает: решение 751 — какой продаже самый полный стакан можно и дешевле какой цены по нему не продавать:
//! • off — работа без него: выбор «довезти / продать на A» (core/partial.rs), у продажи обратно порога нет;
//! • for_deal — сделка с вложенным 0 у автомата: всё как до 751 (суд Г5, О2) — видимую часть бот продаёт сам;
//! • guard — цена порога для лимита; порога нет (срок «Ожидания», частичная покупка, себестоимость остатка не известна) — автомат по
//!   самому полному стакану не продаёт, решает человек. Рыночный ордер 268 — как был.
//! Кто вызывает: core/trade_ops.rs, core/relay_part.rs, core/relay_part_target.rs, core/partial.rs, core/deep_book.rs (is_off).
//! От чего зависит: risk_count.rs, exec_book.rs (Book), types (Remeasure.limit — core/remeasure.rs), tokio (task_local).
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;

use crate::core::types::{OwnPx, Remeasure};

use super::exec_book::Book;
use super::op_error::OpError;

tokio::task_local! {
    static OFF: ();
}

/// Работа без самого полного стакана. Принимает: работу. Возвращает: её итог. Ошибок нет.
pub async fn off<F: Future>(work: F) -> F::Output {
    OFF.scope((), work).await
}

/// Что делает: работа над продажей сделки; вложено 0 и не человек — без самого полного стакана, как до 751 (суд Г5, О2): порога у
/// такой сделки нет, видимую часть бот продаёт сам. Работа — в куче: путь продажи чувствителен к стеку (решение 389). Принимает:
/// сделку, работу. Возвращает: её же, готовую к ожиданию. Ошибок нет.
pub(super) fn for_deal<'a, F>(deal: &super::deal::Deal, work: F) -> Pin<Box<dyn Future<Output = F::Output> + Send + 'a>>
where
    F: Future + Send + 'a,
{
    let plain = deal.invested.is_zero() && !super::risk_count::is_manual();
    if plain { Box::pin(off(work)) } else { Box::pin(work) }
}

/// Идёт ли работа без самого полного стакана. Ошибок нет.
pub(super) fn is_off() -> bool {
    OFF.try_with(|_| ()).is_ok()
}

/// Что делает: цена порога для лимитной продажи по самому полному стакану (шапка, guard). Принимает: стакан котировки, нижнюю
/// цену части (решение 661), границу продажи (remeasure.rs), рыночный ли ордер. Возвращает: ниже какой цены лимит не ставить;
/// None — стакан обычный, ордер рыночный или нажал человек без порога. Ошибка: порога нет, а продаёт автомат — ордера нет.
pub(super) fn guard(book: Option<&Book>, part: Option<OwnPx>, sale: Option<&Remeasure>, market: bool) -> Result<Option<OwnPx>, OpError> {
    if market {
        return Ok(None);
    }
    if book.is_none_or(|b| b.snap.asked().is_none()) {
        // Решение 770: человек продаёт по показанной цене — дешевле неё ордера нет (remeasure.rs). Прочим её никто не ставит.
        return Ok(sale.and_then(Remeasure::least).map(OwnPx::new));
    }
    let limit = part.or(sale.and_then(|r| r.limit).map(OwnPx::new));
    if limit.is_none() && !super::risk_count::is_manual() {
        let text = "обычного стакана на всё не хватает, а порога убытка нет — по самому полному стакану бот сам не продаёт, решает человек (решение 751)";
        return Err(OpError::from(text.to_string()));
    }
    Ok(limit)
}
