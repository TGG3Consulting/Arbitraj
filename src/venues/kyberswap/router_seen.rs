//! Файл: venues/kyberswap/router_seen.rs
//! Что делает: решение 586 (критика, п. 2) — адреса роутеров, которые вернул API KyberSwap с запуска бота. Своей
//! настройки у роутера нет: адрес приходит только в ответе (rest.rs routerAddress), и approve идёт на него
//! (trade.rs). Экран «Разрешения» берёт их отсюда. После перезапуска — пусто до первой котировки.
//! Кто вызывает: quote.rs, trade.rs (note); venues/bsc_dex/allow/sources.rs (all).
//! От чего зависит: ничего. Настройки: нет.

use std::collections::BTreeSet;
use std::sync::Mutex;

use alloy_primitives::Address;

static SEEN: Mutex<BTreeSet<Address>> = Mutex::new(BTreeSet::new());

/// Запоминает адрес роутера из ответа API. Ошибок нет.
pub fn note(router: Address) {
    if !router.is_zero() {
        SEEN.lock().unwrap_or_else(|p| p.into_inner()).insert(router);
    }
}

/// Все адреса, виденные с запуска. Ошибок нет.
pub fn all() -> Vec<Address> {
    SEEN.lock().unwrap_or_else(|p| p.into_inner()).iter().copied().collect()
}
