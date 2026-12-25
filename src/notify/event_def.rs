//! Файл: notify/event_def.rs
//! Что делает: вид записи события уведомлений и её кнопки. Вынесено из catalog.rs.
//! Кто вызывает: catalog.rs (реэкспорт — прежние пути целы). От чего зависит: serde. Настройки: нет.

use serde::Serialize;

/// Описание события уведомлений.
#[derive(Debug, Clone, Serialize)]
pub struct EventDef {
    /// Код события — ключ области «событие» в настройках.
    pub code: &'static str,
    /// Группа на экране «Уведомления».
    pub group: &'static str,
    /// Что это за событие — по-русски.
    pub title: &'static str,
    /// Кнопки под сообщением в Telegram (пусто — без кнопок; кнопки записей «Ручного управления» — не отсюда, а из
    /// самих записей, core/manual_feed.rs, решение 156). Нажатие принимается только
    /// из настроенного чата notify.telegram_chat и превращается в команду ядру (решение 37).
    pub buttons: &'static [ButtonDef],
}

/// Кнопка под сообщением Telegram.
#[derive(Debug, Clone, Serialize)]
pub struct ButtonDef {
    /// Код кнопки — уходит в callback_data вместе с id объекта (например алерта).
    pub code: &'static str,
    /// Надпись на кнопке.
    pub title: &'static str,
}
