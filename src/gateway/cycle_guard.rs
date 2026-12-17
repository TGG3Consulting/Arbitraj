//! Файл: gateway/cycle_guard.rs
//! Что делает: допуск новой отправки цикла, включая approve (наблюдение уже переданной операции выполняется отдельно), и
//! два крючка той же области сделки цикла (решение 573, Я2, К1, Л1–Л3):
//! - accepted() — «отправка началась»: канал принял транзакцию (send/ready.rs) или отправка вернула Ok при неясном ответе
//!   каналов (exec/txs.rs, exec/bundle_send.rs, К4/Л2); первый вызов в области шлёт сигнал ядру (oneshot в замыкании ядра);
//! - spend(SpendIn) — перед первой подачей каждой подписанной транзакции: ядро поднимает резерв худшего убытка сделки в
//!   дневном лимите до точной суммы (core/day_reserve.rs) или отказывает (Err без tx → Refused до подачи).
//!
//! Вне области (все сделки CEX↔DEX, службы) крючки — одно чтение task_local (`try_with`) без замков, аллокаций и await:
//! accepted() ничего не делает, spend() возвращает Ok — суммы, порядок подписи и подачи прежние (design 4.11 п. 3, 4а;
//! раздел 10). Арифметика — только внутри замыкания ядра (Л3): на месте вызова передаются уже вычисленные значения.
//! Кто вызывает: core/cycle_deal.rs, core/proceeds_convert.rs (scope, scope_with); venues/bsc_dex/send/ready.rs
//! (before_post, accepted), venues/bsc_dex/exec/{txs, bundle_send}.rs (spend, accepted); send/mod.rs (active).
//! От чего зависит: gateway/errors.rs, alloy-primitives (U256), tokio (task_local).
//! Настройки: нет.

use crate::gateway::errors::GatewayResult;
use alloy_primitives::U256;
use std::future::Future;

tokio::task_local! {
    static CHECK: Box<dyn Fn() -> GatewayResult<()> + Send + Sync>;
    static ACCEPTED: Box<dyn Fn() + Send + Sync>;
    static SPEND: Box<dyn Fn(&SpendIn) -> GatewayResult<()> + Send + Sync>;
}

/// Решение 573 (К1, Л1, Л3): значения подписанной транзакции перед первой подачей — как их уже посчитал адаптер (wei).
/// Без арифметики на месте вызова; формулу считает ядро (core/day_reserve.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpendIn {
    /// need + плата L1/оператора OP Stack (exec/txs.rs base_need): value + цена × газ + чаевые + цена × газ чаевых + L1.
    pub base_need: U256,
    /// Газ вариантов чаевых executeWithTip (exec/txs.rs extra_payment); 0 — без вариантов.
    pub extra_payment: U256,
    /// value транзакции (при откате возвращается).
    pub value: U256,
    /// Чаевые канала: (сумма wei, лимит газа их перевода); None — без чаевых.
    pub tip_cost: Option<(U256, u64)>,
    /// Лимит газа транзакции (для выделения платы L1 из base_need).
    pub gas: u64,
    /// Потолок цены газа подписи (legacy — цена, тип 2 — maxFeePerGas).
    pub cap: U256,
}

/// Область допуска отправки цикла (как раньше): только проверка перед подачей. Принимает: проверку, работу.
pub async fn scope<T>(
    check: impl Fn() -> GatewayResult<()> + Send + Sync + 'static,
    work: impl Future<Output = T>,
) -> T {
    CHECK.scope(Box::new(check), work).await
}

/// Решение 573: область допуска с крючками «отправка началась» и «резерв перед подачей». Принимает: проверку, сигнал,
/// резерв, работу. Возвращает: итог работы.
pub async fn scope_with<T>(
    check: impl Fn() -> GatewayResult<()> + Send + Sync + 'static,
    accepted: impl Fn() + Send + Sync + 'static,
    spend: impl Fn(&SpendIn) -> GatewayResult<()> + Send + Sync + 'static,
    work: impl Future<Output = T>,
) -> T {
    let inner = SPEND.scope(Box::new(spend), work);
    let mid = ACCEPTED.scope(Box::new(accepted), inner);
    CHECK.scope(Box::new(check), mid).await
}

pub fn active() -> bool {
    CHECK.try_with(|_| ()).is_ok()
}

pub fn before_post() -> GatewayResult<()> {
    CHECK.try_with(|check| check()).unwrap_or(Ok(()))
}

/// Решение 573 (Я2, К4, Л2): транзакция принята каналом или ушла при неясном ответе — сигнал ядру. Вне области — ничего.
pub fn accepted() {
    let _ = ACCEPTED.try_with(|f| f());
}

/// Решение 573 (К1, Л1, Л3): резерв худшего убытка перед первой подачей. Вне области — Ok без работы.
/// Ошибки: отказ ядра (не помещается в остаток дневного лимита) — транзакция не подаётся.
pub fn spend(x: SpendIn) -> GatewayResult<()> {
    SPEND.try_with(|f| f(&x)).unwrap_or(Ok(()))
}
