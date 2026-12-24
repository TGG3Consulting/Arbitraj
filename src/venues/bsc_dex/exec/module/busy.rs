//! Файл: venues/bsc_dex/exec/module/busy.rs
//! Что делает: решение 610 (П3) — одно размещение или запись модуля на DEX: очередь кошелька у каждого кошелька своя, и два
//! кошелька разместили бы два модуля, а второй переписал бы dex.router. Отметка снимается при выходе любым путём.
//! Кто вызывает: exec/module/deploy.rs (deploy, record). От чего зависит: ctx.rs. Настройки: нет.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, PoisonError};

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::super::ctx::Ctx;

/// Площадка и id DEX.
type Key = (&'static str, String);

/// DEX, чей модуль сейчас размещается или записывается.
static PLACING: LazyLock<Mutex<HashSet<Key>>> = LazyLock::new(Default::default);

/// Отметка «модуль DEX размещается».
pub(super) struct Busy(Key);

impl Busy {
    /// Ставит отметку. Принимает: окружение, id DEX. Ошибки: NotApplicable — уже стоит.
    pub(super) fn take(ctx: &Ctx, id: &str) -> GatewayResult<Self> {
        let key = (ctx.place.id, id.to_string());
        if !PLACING.lock().unwrap_or_else(PoisonError::into_inner).insert(key.clone()) {
            return Err(ctx.err(ErrorCode::NotApplicable, format!("модуль этого DEX уже размещается ({id}) — дождитесь итога")));
        }
        Ok(Self(key))
    }
}

impl Drop for Busy {
    /// Снимает отметку. Ошибок нет.
    fn drop(&mut self) {
        PLACING.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.0);
    }
}
