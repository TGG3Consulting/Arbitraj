//! Файл: venues/bsc_dex/exec/replace.rs
//! Что делает: решение 497 (R1, spec-Q-v12 §2.1; Р14 Б1) — сборщик замещения продажи выхода. Своп своего сборщика,
//! ушедший веткой без брони (exec/swap_send.rs send_swap — не прямой рынок Codex, не варианты чаевых), отправляется
//! внутри task-local REPLACE: замыкание Rebuild пересобирает ТОТ ЖЕ путь на свежих состояниях пулов (как пересборка
//! после разрешений, exec/trade_direct.rs) и отдаёт новый Plan; send_swap сверяет router, token_out и вид value с
//! исходным и строит calldata с ИСХОДНЫМ base. exec/txs.rs кладёт его в Watch.replace (только транзакция без брони:
//! не денежный шаг, без вариантов, без settlement), трекер (send/track_step.rs) зовёт на сроке. Любой отказ сборки —
//! «собрать нельзя» → пустая отмена (правило интегратора: при сомнении — отмена, а не риск).
//! Кто вызывает: exec/swap_send.rs (scope), exec/txs.rs (current), send/track_step.rs (через Watch).
//! От чего зависит: tokio (task_local), alloy_primitives.
//! Настройки: нет (настройки пересборки читает сам вызов сделки — его замыкание).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use alloy_primitives::{Address, Bytes, U256};

use crate::gateway::errors::GatewayResult;

/// Собранное замещение: куда, calldata, value.
#[derive(Debug, Clone)]
pub struct Rebuilt {
    pub to: Address,
    pub data: Bytes,
    pub value: U256,
}

/// Будущее сборки.
pub type RebuildFut = Pin<Box<dyn Future<Output = GatewayResult<Rebuilt>> + Send>>;

/// Сборщик замещения: каждый вызов — новая сборка на свежих состояниях.
pub type Rebuild = Arc<dyn Fn() -> RebuildFut + Send + Sync>;

/// Пересборка ТОГО ЖЕ плана свопа на свежих состояниях (замыкание вызова сделки: exec/trade_direct.rs).
pub type PlanRebuild = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = GatewayResult<super::plan::Plan>> + Send>>
        + Send
        + Sync,
>;

tokio::task_local! {
    /// Сборщик замещения отправки, идущей в этой задаче.
    static REPLACE: Rebuild;
}

/// Работа под сборщиком замещения. Принимает: сборщик, работу. Возвращает: её итог. Ошибок нет.
pub async fn scope<T>(rb: Rebuild, f: impl Future<Output = T>) -> T {
    REPLACE.scope(rb, f).await
}

/// Сборщик текущей задачи (None — замещения нет). Ошибок нет.
pub fn current() -> Option<Rebuild> {
    REPLACE.try_with(Clone::clone).ok()
}
