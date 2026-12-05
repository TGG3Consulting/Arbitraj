//! Файл: venues/bsc_dex/exec/op_label.rs
//! Что делает: решение 497 (E1, spec-Q §3.2) — подпись операции для алерта застревания очереди: «продажа EDEN»,
//! «покупка EDEN», «approve EDEN». Ставится в начале сделки (exec/trade.rs scope) на всю её задачу; разрешения внутри
//! сделки помечаются approving (exec/swap_send.rs). Читает exec/txs.rs до отправки исходной — в Watch.op (после
//! отправки ничего не перечитывается, решение 398). Вне сделки (вывод, служебные) — «транзакция».
//! Кто вызывает: exec/trade.rs, exec/swap_send.rs, exec/txs.rs.
//! От чего зависит: core/types (Side), tokio (task_local).
//! Настройки: нет.

use std::future::Future;

use crate::core::types::Side;

tokio::task_local! {
    /// Монета и вид сделки этой задачи.
    static OP: (Side, String);
    /// Идёт отправка разрешения внутри сделки.
    static APPROVE: ();
}

/// Что делает: выполняет сделку с подписью операции. Принимает: вид сделки, монету (тикер), её будущее. Возвращает: итог будущего.
/// Ошибок нет.
pub async fn scope<F: Future>(side: Side, coin: String, fut: F) -> F::Output {
    OP.scope((side, coin), fut).await
}

/// Что делает: выполняет отправку разрешения с пометкой «approve». Принимает: будущее. Возвращает: его итог. Ошибок нет.
pub async fn approving<F: Future>(fut: F) -> F::Output {
    APPROVE.scope((), fut).await
}

/// Подпись операции текущей задачи (см. шапку). Ошибок нет.
pub fn current() -> String {
    let approve = APPROVE.try_with(|_| ()).is_ok();
    match OP.try_with(|(side, coin)| (*side, coin.clone())) {
        Ok((_, coin)) if approve => format!("approve {coin}"),
        Ok((Side::Sell, coin)) => format!("продажа {coin}"),
        Ok((Side::Buy, coin)) => format!("покупка {coin}"),
        Err(_) if approve => "approve".into(),
        Err(_) => "транзакция".into(),
    }
}
