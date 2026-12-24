//! Файл: api/detached.rs
//! Что делает: действие с деньгами по кнопке доводится до конца, даже если вкладку закрыли: соединение оборвалось — axum
//! сбрасывает обработчик на ближайшем ожидании, и запись адреса после блока не выполнилась бы. Работа идёт своей задачей
//! tokio, обработчик только ждёт её итог (решение 610, правка П1). Данные — у задачи (move), замки снимаются в ней же.
//! Команды человека (перевод, «Купить газ», продажа, обмен — api/control.rs) уже идут своей задачей: core/commands.rs
//! command_with (решение 110).
//! Кто вызывает: api/modules.rs, api/dex_executor.rs, api/borrower.rs (deploy), api/allowances.rs (revoke).
//! От чего зависит: tokio, api/state.rs (ApiError). Настройки: нет.

use std::future::Future;

use axum::http::StatusCode;

use super::state::ApiError;

/// Выполняет `work` отдельной задачей и ждёт итог. Возвращает: итог работы. Ошибки: ошибка работы; 500 — задача
/// прервана (паника): что ушло в сеть, видно в журнале.
pub async fn run<T: Send + 'static>(work: impl Future<Output = Result<T, ApiError>> + Send + 'static) -> Result<T, ApiError> {
    tokio::spawn(work).await.unwrap_or_else(|e| {
        let why = format!("работа прервана ({e}) — проверьте журнал и транзакции кошелька, прежде чем повторять");
        Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, why))
    })
}

#[cfg(test)]
mod tests {
    /// Обработчики, которые шлют транзакцию сами, идут через run: сами блок не ждут. Сброс обработчика после отправки —
    /// tests/module_deploy_610_send.rs.
    #[test]
    fn sending_handlers_are_detached() {
        for (file, name, text) in [
            ("modules.rs", "deploy", include_str!("modules.rs")),
            ("dex_executor.rs", "deploy", include_str!("dex_executor.rs")),
            ("borrower.rs", "deploy", include_str!("borrower.rs")),
            ("allowances.rs", "revoke", include_str!("allowances.rs")),
        ] {
            let body = text.split_once(&format!("pub async fn {name}(")).expect(file).1;
            let end = body.find("\n}\n").expect(file);
            assert!(body[..end].contains("detached::run(async move {"), "{file} {name}: работа оборвётся вместе с вкладкой");
        }
    }
}
