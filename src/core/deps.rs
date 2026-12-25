//! Файл: core/deps.rs
//! Что делает: всё, чем пользуется ядро снаружи (шлюз, настройки, журнал, уведомления, база,
//! поток изменений настроек), и короткие помощники: запись в журнал и уведомление одной строкой.
//! Кто вызывает: core/engine.rs (создаёт), все модули ядра (пользуются).
//! От чего зависит: gateway/registry, settings, storage (db, journal), notify/dispatch.
//! Настройки: нет.
//!
//! Ядро не знает о конкретных площадках: к ним — только через реестр шлюза (gateway/registry.rs).

use serde_json::Value;
use tokio::sync::broadcast;

use crate::gateway::registry::Registry;
use crate::notify::dispatch::Notifier;
use crate::settings::live::{Change, Watch};
use crate::settings::store::Store;
use crate::storage::db::Db;
use crate::storage::journal::{Journal, Level};

/// Зависимости ядра. Дешёво клонируются.
#[derive(Clone)]
pub struct Deps {
    /// Реестр адаптеров шлюза — единственный путь к площадкам.
    pub gw: Registry,
    pub settings: Store,
    pub journal: Journal,
    pub notifier: Notifier,
    pub db: Db,
    /// Поток изменений настроек — чтобы ждать, пока Тигран задаст нужную настройку.
    pub changes: broadcast::Sender<Change>,
    /// Размер очередей ядра (аргумент запуска --live-buffer, cli.rs).
    pub buffer: usize,
    /// Папка данных (аргумент запуска --data-dir): файлы эпизодов — <data_dir>/episodes (решение 74).
    pub data_dir: std::path::PathBuf,
}

impl Deps {
    /// Пишет запись в журнал (вид — «core.<что>»). Ошибка журнала уже выведена в лог процесса.
    /// Принимает: уровень, вид, площадку (если есть), текст, данные.
    pub async fn log(
        &self,
        level: Level,
        kind: &str,
        venue: Option<&str>,
        message: impl Into<String>,
        data: Option<Value>,
    ) {
        let message = message.into();
        match level {
            Level::Error => tracing::error!(kind, venue, "{message}"),
            Level::Warn => tracing::warn!(kind, venue, "{message}"),
            Level::Info => tracing::info!(kind, venue, "{message}"),
        }
        let _ = self.journal.write(level, kind, venue, message, data).await;
    }

    /// Уведомление в Telegram по коду из notify/catalog.rs (уйдёт, только если событие включено).
    /// Принимает: код события, площадку, текст. Ошибок нет: всё пишет notify в журнал.
    pub async fn notify(&self, code: &str, venue: Option<&str>, text: &str) {
        // Решение 670: закрытая продажа повторяется — о том же «монета застряла» второй раз не говорим.
        if code == "stuck.detected" && super::closed_wait::hushed() {
            return;
        }
        self.notifier.send(code, venue, text).await;
    }

    /// То же, что notify, и ещё в чаты ролей по таблице notify/routes.rs (решение 176: закрытие сделки — «Сделки» или
    /// «Неудачные» по знаку итога). Принимает: код, площадку, текст, признак. Ошибок нет.
    pub async fn notify_tagged(
        &self,
        code: &str,
        venue: Option<&str>,
        text: &str,
        tag: crate::notify::routes::Tag,
    ) {
        self.notifier.send_tagged(code, venue, text, tag).await;
    }

    /// Решение 408 (t193): как notify, с кнопками самого события (notify/acts.rs: «Снять паузу», «Снять карантин» …).
    /// Принимает: код, площадку, текст, кнопки (пусто — как notify). Ошибок нет.
    pub async fn notify_acts(
        &self,
        code: &str,
        venue: Option<&str>,
        text: &str,
        acts: Vec<crate::notify::acts::Act>,
    ) {
        self.notifier.send_acts(code, venue, text, acts).await;
    }

    /// Решение 408: как notify_tagged (и в чаты ролей), с кнопками события. Ошибок нет.
    pub async fn notify_tagged_acts(
        &self,
        code: &str,
        venue: Option<&str>,
        text: &str,
        tag: crate::notify::routes::Tag,
        acts: Vec<crate::notify::acts::Act>,
    ) {
        self.notifier
            .send_tagged_acts(code, venue, text, tag, acts)
            .await;
    }

    /// Подписка на изменения настроек с нужными префиксами имён. Пустой список — все изменения.
    pub fn watch(&self, prefixes: &[&str]) -> Watch {
        Watch::new(
            self.changes.subscribe(),
            prefixes.iter().map(|p| p.to_string()).collect(),
        )
    }
}
