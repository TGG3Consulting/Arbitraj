//! Файл: venues/bsc_dex/pools/books/before_order.rs
//! Что делает: решение 585 ч. 4 (суд 23.12.2026) — чтение пулов перед ордером: книга Clober V1 читается ровно одним шагом.
//! Лучшая цена вышла из окна прошлого чтения — отказ LEFT до отправки, второго шага нет; пул уходит на внеочередное
//! фоновое чтение (books/load.rs loaded → settle_reread.rs reread: до него недостоверен, читает новая голова), сделка по
//! нему — со следующего. Метка — на задаче tokio; фоновое чтение и сверка идут без неё (до двух шагов).
//! Кто вызывает: quote/verify.rs, quote/cycle_legs.rs, exec/quoter_refetch.rs (scope), books/{load, clober_walk}.rs.
//! От чего зависит: pools/fusion_book.rs (isolated — решение 463), tokio (task_local). Настроек нет.
use std::future::Future;

/// Причина отказа: лучшая цена стороны не в прочитанном окне.
pub const LEFT: &str = "цена вышла из прочитанного окна";

tokio::task_local! {
    static ACTIVE: ();
}

/// Чтение `f` пулов сделки перед ордером: книги — одним шагом, оракул THENA Fusion — не в книгу (isolated). Ошибок нет.
pub async fn scope<F: Future>(f: F) -> F::Output {
    ACTIVE.scope((), super::super::fusion_book::isolated(f)).await
}

/// Идёт ли чтение перед ордером. Ошибок нет.
pub(super) fn active() -> bool {
    ACTIVE.try_with(|()| ()).is_ok()
}
