//! Файл: api/detached.rs
//! Что делает: действие с деньгами по кнопке доводится до конца, даже если вкладку закрыли: соединение оборвалось — axum
//! сбрасывает обработчик на ближайшем ожидании, и запись адреса после блока не выполнилась бы. Работа идёт своей задачей
//! tokio, обработчик только ждёт её итог (решение 610, правка П1). Данные — у задачи (move), замки снимаются в ней же.
//! Кто вызывает: api/modules.rs (deploy), api/dex_executor.rs (deploy).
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
    /// Обе кнопки размещения идут через run: обработчик сам не ждёт блок. Сброс обработчика после отправки —
    /// venues/bsc_dex/exec/module/send_tests.rs.
    #[test]
    fn both_deploy_handlers_are_detached() {
        for (file, text) in [("modules.rs", include_str!("modules.rs")), ("dex_executor.rs", include_str!("dex_executor.rs"))] {
            let deploy = text.split_once("pub async fn deploy(").expect(file).1;
            let end = deploy.find("\n}\n").expect(file);
            assert!(deploy[..end].contains("detached::run(async move {"), "{file}: размещение оборвётся вместе с вкладкой");
        }
    }
}
