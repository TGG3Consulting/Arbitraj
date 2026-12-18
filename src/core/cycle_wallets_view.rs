//! Файл: core/cycle_wallets_view.rs
//! Что делает: решение 573 (этап 7, design 13 «Маппинг кошельков») — состояние каждого кошелька списка «DEX ↔ DEX»
//! площадки для экрана: «в сделке» / «в обмене» (память cycle_wallets — операция в полёте), «очередь занята» / «очередь
//! остановлена» / «очередь просрочена» (последнее событие очереди nonce), «пауза» (сверка, N откатов подряд, исход
//! неизвестен — с причиной), иначе «свободен»; отдельно — допущен ли заёмщик FlashCycle (режим займа; без него кошельку
//! только режим кошелька — З3). Те же источники, что cycle_wallets::free (порядок проверок тот же), только чтение.
//! При одном кошельке (X = 1) проход идёт прежним путём без памяти cycle_wallets — «в сделке» там видно как «очередь
//! занята» (событие очереди nonce).
//! Кто вызывает: api/wallets_list.rs (GET списка строки — поле states).
//! От чего зависит: cycle_wallets.rs (list, borrower_ok, память Busy), engine.rs (рынок — очереди, риск — паузы),
//! wallet_pause.rs (key).
//! Настройки: нет (список — экран «Маппинг кошельков»).

use serde::Serialize;

use crate::core::types::{DexAccountId, VenueId, WalletQueueState};

use super::engine::{Core, lk};

/// Состояние кошелька списка для экрана.
#[derive(Debug, Clone, Serialize)]
pub struct WalletState {
    pub wallet: String,
    /// «свободен» / «в сделке» / «в обмене» / «очередь занята» / «очередь остановлена» / «очередь просрочена» / «пауза».
    pub state: String,
    /// Подробность: причина остановки очереди или паузы.
    pub why: Option<String>,
    /// Заёмщик FlashCycle допущен (режим займа).
    pub borrower: bool,
}

/// Что делает: состояния кошельков списка «DEX ↔ DEX» площадки по порядку. Принимает: ядро, площадку. Ошибок нет.
pub fn states(core: &Core, v: &VenueId) -> Vec<WalletState> {
    super::cycle_wallets::list(core, v)
        .into_iter()
        .map(|w| {
            let (state, why) = state_of(core, v, &w);
            let borrower = super::cycle_wallets::borrower_ok(core, v, &w);
            WalletState { wallet: w, state, why, borrower }
        })
        .collect()
}

/// Состояние одного кошелька (порядок — как cycle_wallets::free). Ошибок нет.
fn state_of(core: &Core, v: &VenueId, w: &str) -> (String, Option<String>) {
    if let Some(what) = lk(&core.inner.cycles.busy.0).wallets.get(&(v.clone(), w.to_string())) {
        return (format!("в {}", if *what == "обмен" { "обмене" } else { "сделке" }), None);
    }
    let key = (v.clone(), Some(DexAccountId(w.to_string())));
    {
        let m = crate::market_rd!(core.inner.market);
        match m.queues.get(&key) {
            Some(WalletQueueState::Busy { nonce, .. }) => {
                return ("очередь занята".into(), Some(format!("nonce {nonce}")));
            }
            Some(WalletQueueState::Halted { reason, .. }) => {
                return ("очередь остановлена".into(), Some(reason.clone()));
            }
            _ => {}
        }
        if m.overdue.contains(&key) {
            return ("очередь просрочена".into(), None);
        }
    }
    let pk = super::wallet_pause::key(core, v, w);
    let r = lk(&core.inner.risk);
    if let Some(p) = r.wallet_paused.get(&pk) {
        return ("пауза".into(), Some(p.why.clone()));
    }
    if let Some(o) = r.wallet_outcome.get(&pk) {
        return ("пауза".into(), Some(o.pause.why.clone()));
    }
    ("свободен".into(), None)
}
