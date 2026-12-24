//! Файл: core/cycle_wallets_view.rs
//! Что делает: решение 573 (этап 7, design 13 «Маппинг кошельков») — состояние каждого кошелька списка «DEX ↔ DEX»
//! площадки для экрана: «в сделке» / «в обмене» (память cycle_wallets — операция в полёте), «очередь занята» / «очередь
//! остановлена» / «очередь просрочена» (последнее событие очереди nonce), «пауза» (сверка, N откатов подряд, исход
//! неизвестен — с причиной), иначе «свободен»; отдельно — допущен ли заёмщик FlashCycle (режим займа; без него кошельку
//! только режим кошелька — З3). Те же источники, что cycle_wallets::free (порядок проверок тот же), только чтение.
//! При одном кошельке (X = 1) проход идёт прежним путём без памяти cycle_wallets — «в сделке» там видно как «очередь
//! занята» (событие очереди nonce).
//! Решение 620 (К26): expected — кошелёк, которым цикл пошёл бы сейчас, или причина, почему кошелька нет (тот же выбор, что
//! у сделки, — cycle_wallets::pick_for; у сигнала своего кошелька нет). Базы может не оказаться — сделка возьмёт следующий.
//! Кто вызывает: api/wallets_list.rs (GET списка строки — поле states), api/dex.rs (сигналы циклов — expected).
//! От чего зависит: cycle_wallets.rs (list, borrower_ok, память Busy), engine.rs (рынок — очереди, риск — паузы),
//! wallet_pause.rs (key).
//! Настройки: нет (список — экран «Маппинг кошельков»).

use serde::Serialize;

use crate::core::types::{DexAccountId, DexCycle, VenueId, WalletQueueState};

use super::cycle_wallets::{self, Skip};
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

/// Кошелёк сигнала цикла для экрана: имя или причина, почему его нет.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CycleWallet {
    /// Имя кошелька; None — сейчас цикл не пошёл бы ни с одного.
    pub name: Option<String>,
    pub why: Option<String>,
}

/// Кошелёк, которым цикл `c` пошёл бы сейчас (см. шапку). Только чтение. Ошибок нет.
pub fn expected(core: &Core, c: &DexCycle) -> CycleWallet {
    let list = cycle_wallets::list(core, &c.venue);
    let picked = match list.as_slice() {
        [] => Err("строка «DEX ↔ DEX» на «Маппинге кошельков» пуста".to_string()),
        // Один кошелёк — прежний путь без выбора: он сам и его состояние.
        [one] => match state_of(core, &c.venue, one) {
            (s, _) if s == FREE => Ok(one.clone()),
            (s, why) => Err(why.map_or(s.clone(), |w| format!("{s}: {w}"))),
        },
        _ => cycle_wallets::pick_for(core, &c.venue, c, &list).map(|w| w.0).map_err(|s| match s {
            Skip::Next(why) | Skip::Stop(why) => why,
        }),
    };
    match picked {
        Ok(id) => {
            let known = core.inner.deps.settings.accounts().wallets().into_iter().find(|w| w.id == id);
            CycleWallet { name: Some(known.map_or(id, |w| w.name)), why: None }
        }
        Err(why) => CycleWallet { name: None, why: Some(why) },
    }
}

/// Состояние «свободен».
const FREE: &str = "свободен";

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
    (FREE.into(), None)
}
