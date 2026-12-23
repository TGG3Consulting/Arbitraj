//! Файл: core/types/shared_arc.rs
//! Что делает: решение 581 (этап 2, критика В2) — сериализация `Option<Arc<T>>` как `Option<T>`: большие части состояния
//! пула (слова Ambient, полосы LLAMMA) держатся за Arc — клон Entry их не копирует; формат JSON тот же, что без Arc.
//! Кто вызывает: core/types/llamma.rs, core/types/ambient.rs (`#[serde(with = "super::shared_arc")]`).
//! От чего зависит: serde.
//! Настройки: нет.

use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Пишет значение под Arc как есть. Ошибок сверх serde нет.
pub fn serialize<T: Serialize, S: Serializer>(v: &Option<Arc<T>>, s: S) -> Result<S::Ok, S::Error> {
    v.as_deref().serialize(s)
}

/// Читает значение и кладёт под Arc. Ошибок сверх serde нет.
pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<Arc<T>>, D::Error> {
    Option::<T>::deserialize(d).map(|v| v.map(Arc::new))
}
