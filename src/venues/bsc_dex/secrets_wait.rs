//! Файл: venues/bsc_dex/secrets_wait.rs
//! Что делает: решение 449 (общее правило, settle-startup-locked) для адаптера DEX — итог проверки, отказавший ТОЛЬКО из-за
//! закрытых секретов (ErrorCode::SecretsLocked: ключ кошелька проб, ключ узла {key}, ключ индексатора), перепроверяется
//! сразу при разблокировке или изменении секретов, а не через полный проход (tax.recheck_interval_s, dex.quoter_check_s,
//! hooks.recheck_interval_s). Механизм — тот же, что у «не задана настройка» (решение 75, settings_wait.rs): у итога
//! хранится имя того, чего он ждёт; для закрытых секретов это псевдоимя KEY (не настройка — в хранилище настроек его
//! нет и быть не может), и при изменении секретов цикл получает набор {KEY} так же, как набор имён изменённых настроек.
//! Ничего не ослабляется: до разблокировки итог остаётся «не проверено» / «не сверено» (не торгуем вслепую).
//! Кто вызывает: check/{taxes, tax_cycle, quoter_verify, quoter_block, quoter_cycle, hooks_head, cycle, pass_cycle,
//! service_tax}.rs, wallet/events.rs.
//! От чего зависит: secrets/wait.rs (changed_since), secrets/vault.rs (generation), gateway/errors.rs.
//! Настройки: нет.

use std::collections::HashSet;

use crate::gateway::errors::{ErrorCode, GatewayError};

/// Псевдоимя «ждёт разблокировки секретов» в списке ожидаемых настроек итога (Why::Config налогов, wait стороны сверки,
/// hook_wait крючка). С именами настроек не совпадает: у них нет пробелов.
pub const KEY: &str = "секреты (разблокировка)";

/// Что делает: имя того, чего ждёт итог с этой ошибкой: имя незаданной настройки (GatewayError.setting), а при закрытых
/// секретах — KEY. Принимает: ошибку. Возвращает: имя или None (ждать нечего — обычный сбой). Ошибок нет.
pub fn waits(e: &GatewayError) -> Option<String> {
    e.setting
        .clone()
        .or_else(|| (e.code == ErrorCode::SecretsLocked).then(|| KEY.to_string()))
}

/// Что делает: причина и имя ожидания (waits) из ошибки — пара Fail проверок (сверка, крючки). Принимает: ошибку.
/// Возвращает: (текст, имя ожидания). Ошибок нет.
pub fn split(e: GatewayError) -> (String, Option<String>) {
    let wait = waits(&e);
    (e.message, wait)
}

/// Что делает: номер изменения секретов сейчас — задача запоминает его при старте (secrets::vault::generation). Ошибок нет.
pub fn now() -> u64 {
    crate::secrets::vault::generation()
}

/// Что делает: ожидание изменения секретов после номера `seen` (разблокировка, изменение, блокировка) — ветка
/// `tokio::select!` цикла проверок. Номер уже другой (разблокировали, пока шла проверка) — сразу. Принимает: номер,
/// учтённый задачей (обновляется). Возвращает: набор {KEY} — как набор изменённых настроек (settings_wait::drain).
/// Ошибок нет.
pub async fn next(seen: &mut u64) -> HashSet<String> {
    *seen = crate::secrets::wait::changed_since(*seen).await;
    HashSet::from([KEY.to_string()])
}
