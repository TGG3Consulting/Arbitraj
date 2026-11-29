//! Файл: settings/live.rs
//! Что делает: изменения настроек на лету. Каждое изменение рассылается всем подписчикам;
//! компонент подписывается на нужные ему имена и применяет новое значение без перезапуска.
//! Отбор по области (аудит нескольких сетей: bsc_dex, base_dex, eth_dex): подписка может отбирать изменения не только
//! по имени, но и по области (Change.scope) — scoped(фильтр). Правило площадки DEX — settings/dex_key.rs place_filter:
//! правка dex.* у одной сети не будит наблюдателей другой; общие настройки (Global) будят всех.
//! Кто вызывает: settings/store.rs (рассылает), компоненты и api/ws.rs (слушают).
//! От чего зависит: tokio::sync::broadcast, settings/value.rs.
//! Настройки: нет.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;

use tokio::sync::broadcast;

use super::value::Scope;

/// Одно изменение настройки.
#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub name: String,
    pub scope: Scope,
    /// Старое значение; None — не было задано.
    pub old: Option<Value>,
    /// Новое значение; None — очищено.
    pub new: Option<Value>,
    /// Кто поменял.
    pub by: String,
    pub at: DateTime<Utc>,
}

impl Change {
    /// Понятная строка для журнала и Telegram: «имя [область]: старое → новое (кто: …)».
    pub fn describe(&self) -> String {
        let shown = |v: &Option<Value>| {
            v.as_ref()
                .map(|x| x.to_string())
                .unwrap_or_else(|| "не задано".into())
        };
        format!(
            "{} [{}]: {} → {} (кто: {})",
            self.name,
            self.scope.to_key(),
            shown(&self.old),
            shown(&self.new),
            self.by
        )
    }
}

/// Отбор изменений по области: true — изменение этой области интересно подписчику.
pub type ScopeFilter = Arc<dyn Fn(&Scope) -> bool + Send + Sync>;

/// Подписка компонента на изменения своих настроек.
pub struct Watch {
    rx: broadcast::Receiver<Change>,
    /// Префиксы имён, которые интересны компоненту (например «notify.»).
    prefixes: Vec<String>,
    /// Отбор по области (None — любая область, как раньше).
    scope: Option<ScopeFilter>,
}

impl Watch {
    /// Создаёт подписку.
    /// Принимает: приёмник изменений и префиксы имён. Пустой список — все изменения.
    pub fn new(rx: broadcast::Receiver<Change>, prefixes: Vec<String>) -> Self {
        Self {
            rx,
            prefixes,
            scope: None,
        }
    }

    /// Что делает: та же подписка, но только изменения областей, которые пропускает фильтр (например площадка DEX
    /// и её ключи DEX — settings/dex_key.rs place_filter). Принимает: фильтр. Возвращает: подписку. Ошибок нет.
    pub fn scoped(mut self, filter: ScopeFilter) -> Self {
        self.scope = Some(filter);
        self
    }

    /// Ждёт следующее подходящее изменение.
    /// Возвращает: Some(изменение) или None — рассылка закрыта (система останавливается).
    /// Если компонент отстал и пропустил изменения, пишет предупреждение и продолжает:
    /// актуальные значения он всё равно читает из хранилища при каждом использовании.
    pub async fn next(&mut self) -> Option<Change> {
        loop {
            match self.rx.recv().await {
                Ok(c) if self.matches(&c) => return Some(c),
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(skipped = n, "подписчик настроек отстал");
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }

    /// Решение 251: следующее подходящее изменение, которое УЖЕ пришло, без ожидания (склейка пачки изменений в одно
    /// уведомление, notify/settings_watch.rs). Возвращает: Some(изменение) или None — сейчас ничего нет (или рассылка
    /// закрыта: это покажет следующий next). Отставание — как у next: пропуск с предупреждением.
    pub fn try_next(&mut self) -> Option<Change> {
        loop {
            match self.rx.try_recv() {
                Ok(c) if self.matches(&c) => return Some(c),
                Ok(_) => continue,
                Err(broadcast::error::TryRecvError::Lagged(n)) => {
                    tracing::warn!(skipped = n, "подписчик настроек отстал");
                }
                Err(_) => return None,
            }
        }
    }

    /// Решение 279: ждёт подходящее изменение и вычитывает все, что УЖЕ пришли (try_next), — пачка изменений даёт ОДНО
    /// пробуждение тяжёлой работы (полный проход, пересборка подписки), а не по одному на изменение. Работа читает
    /// значения из хранилища сама, поэтому видит итоговое состояние пачки; изменение, пришедшее во время работы,
    /// остаётся в рассылке и даст следующее пробуждение. После первого изменения ожидания нет — отмена в select!
    /// безопасна так же, как у next. Возвращает: Some(сколько изменений склеено, ≥ 1) или None — рассылка закрыта.
    pub async fn next_batch(&mut self) -> Option<usize> {
        self.next().await?;
        let mut n = 1;
        while self.try_next().is_some() {
            n += 1;
        }
        Some(n)
    }

    /// Подходит ли изменение: имя — под префиксы подписки, область — под отбор (если задан). Ошибок нет.
    fn matches(&self, c: &Change) -> bool {
        let name = self.prefixes.is_empty()
            || self.prefixes.iter().any(|p| c.name.starts_with(p.as_str()));
        name && self.scope.as_ref().is_none_or(|f| f(&c.scope))
    }
}
