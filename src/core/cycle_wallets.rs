//! Файл: core/cycle_wallets.rs
//! Что делает: решение 573 (требование Тиграна 17.12.2026; Ю1, Я1–Я3, Н23) — X кошельков направления «DEX ↔ DEX» сети:
//! единственный владелец памяти «кошелёк занят» и «занятые пулы» площадки. Кошелёк списка свободен для новой сделки
//! цикла, если одновременно: (1) у него нет своей операции в полёте — в памяти нет сделки цикла / обмена выручки (ставится
//! синхронно до tokio::spawn, снимается защитником Claim с Drop), и по последнему событию очереди nonce записи нет (Н23)
//! или она Free без overdue (Busy, Halted, overdue — не свободен); (2) нет паузы кошелька (сверка, «N откатов циклов
//! подряд», «исход неизвестен» — Risk.wallet_paused / wallet_outcome); (3) в режиме займа — у кошелька допущен свой
//! заёмщик (borrower_ok). З3 (этап 5): выбор кошелька циклу (pick_for) — ещё и fits: кошельку с заёмщиком только
//! сигналы займа (free — без этого: обмен выручки идёт и с кошелька с заёмщиком). Открытые сделки кошелька (Halted, CEX↔DEX) не участвуют (Я3); монета — замок coin_ride, как
//! раньше. Правило конфликта по пулам: пулы шагов и (кредитор, база) займа всех сделок в полёте + пулы обменов выручки;
//! вторая сделка через тот же пул в том же окне не начинается (откатилась бы и сожгла газ), тот же цикл (тот же ключ =
//! те же пулы) дважды не начнётся.
//! Один кошелёк в списке (X = 1) — этот файл проходом не используется: проход идёт прежним путём (cycle_watch.rs), поведение
//! побайтно как раньше (F90). Кошельков больше одного — launch: W3 (повтор проверки под замком, занять кошелёк и пулы,
//! spawn сделки), W4 (ждать сигнала «отправка началась» или итога; после сигнала есть свободный — проход идёт дальше,
//! нет — ждёт итога), W5 (защитник снимает «занят» и будит площадку).
//! Кто вызывает: core/cycle_watch.rs (all_busy, launch), core/cycle_loan_wallet.rs (pick_for), core/cycle_deal.rs (multi, in_list),
//! core/cycle_risk.rs (borrower_ok), core/proceeds_convert.rs (claim обмена).
//! От чего зависит: engine.rs (рынок — очереди кошельков, риск — паузы), wallet_pause.rs, cycle_state.rs, cycle_deal.rs
//! (Outcome), cycle_plan.rs (CyclePlan), settings/accounts (list_at).
//! Настройки: нет (список — экран «Маппинг кошельков»).

use std::collections::HashMap;
use std::sync::Mutex;


use crate::core::types::{DexAccountId, DexCycle, VenueId, WalletQueueState};
use crate::settings::accounts::ROW_DEX_DEX;

use super::engine::{Core, lk};

pub use super::cycle_launch::{Claim, add_pools, claim, launch};

/// Память занятости: (площадка, кошелёк) → что идёт; (площадка, пул) → кошелёк.
#[derive(Default)]
pub struct Busy(pub(super) Mutex<Inner>);

#[derive(Default)]
pub(super) struct Inner {
    pub(super) wallets: HashMap<(VenueId, String), &'static str>,
    pub(super) pools: HashMap<(VenueId, String), String>,
}

/// Причина: все кошельки списка заняты.
pub const ALL_BUSY: &str = "все кошельки DEX ↔ DEX заняты — круг ждёт освобождения кошелька";
/// Причина: пул в идущей сделке другого кошелька.
pub const POOL_BUSY: &str = "пул в идущей сделке другого кошелька";

/// Кошельки строки «DEX ↔ DEX» площадки по порядку. Принимает: ядро, площадку. Ошибок нет.
pub fn list(core: &Core, v: &VenueId) -> Vec<String> {
    core.inner
        .deps
        .settings
        .accounts()
        .list_at(ROW_DEX_DEX, &v.0)
}

/// Больше одного кошелька в списке. Ошибок нет.
pub fn multi(core: &Core, v: &VenueId) -> bool {
    list(core, v).len() > 1
}

/// Кошелёк в списке строки площадки (проверка допуска отправки при X > 1). Ошибок нет.
pub fn in_list(core: &Core, v: &VenueId, w: &DexAccountId) -> bool {
    list(core, v).contains(&w.0)
}

/// Режим займа: у кошелька допущен свой заёмщик FlashCycle (решение 566, этап 6: заёмщик записан, сверен «Проверить
/// подключение» — исполнитель и версия записаны — и кошелёк не привязан ни к одной строке, кроме DEX ↔ DEX — Б3;
/// settings/accounts/edit_flash.rs flash_admitted, снимок без замка). Ошибок нет.
pub fn borrower_ok(core: &Core, v: &VenueId, wallet: &str) -> bool {
    let acc = core.inner.deps.settings.accounts();
    acc.flash_admitted(&v.0, Some(wallet), |f| f.is_some())
}

/// Пулы цикла для правила конфликта: пулы шагов, (кредитор, база) займа и (общая касса, монета выплаты) — решение 616
/// (580-Н10): второй круг на ту же кассу ждёт первого, а не откатывается. Ошибок нет.
pub fn pools_of(c: &DexCycle) -> Vec<String> {
    let mut out: Vec<String> = c.hops.iter().map(|h| format!("{:?}", h.pool)).collect();
    out.extend(c.hops.iter().filter_map(|h| Some(format!("cash:{:#x}:{:#x}", h.cash_from?, h.token_out))));
    if let Some(f) = &c.flash {
        out.push(format!("lender:{}:{:#x}", f.lender, c.base));
    }
    out
}

/// Своя операция кошелька в полёте: память или занятое событие очереди nonce. Ошибок нет.
fn in_flight(core: &Core, v: &VenueId, w: &str) -> bool {
    if lk(&core.inner.cycles.busy.0)
        .wallets
        .contains_key(&(v.clone(), w.to_string()))
    {
        return true;
    }
    let key = (v.clone(), Some(DexAccountId(w.to_string())));
    let m = crate::market_rd!(core.inner.market);
    matches!(m.queues.get(&key), Some(WalletQueueState::Busy { .. }))
}

/// Свободен ли кошелёк (см. шапку). Принимает: ядро, площадку, кошелёк, режим займа. Ошибок нет.
pub fn free(core: &Core, v: &VenueId, w: &str, flash: bool) -> bool {
    if in_flight(core, v, w) {
        return false;
    }
    let key = (v.clone(), Some(DexAccountId(w.to_string())));
    {
        let m = crate::market_rd!(core.inner.market);
        if matches!(m.queues.get(&key), Some(WalletQueueState::Halted { .. }))
            || m.overdue.contains(&key)
        {
            return false;
        }
    }
    let pk = super::wallet_pause::key(core, v, w);
    let paused = {
        let r = lk(&core.inner.risk);
        r.wallet_paused.contains_key(&pk) || r.wallet_outcome.contains_key(&pk)
    };
    !paused && (!flash || borrower_ok(core, v, w))
}

/// З3 (суд «Этап 6 ПРИНЯТ», этап 5): режим сигнала подходит кошельку — кошельку с допущенным заёмщиком только сигналы
/// займа, без заёмщика — только режима кошелька. Ошибок нет.
pub fn fits(core: &Core, v: &VenueId, w: &str, flash: bool) -> bool {
    flash == borrower_ok(core, v, w)
}

/// З3: причина «режим сигнала не подходит ни одному кошельку». Ошибок нет.
pub fn mode_why(flash: bool) -> &'static str {
    if flash { NO_BORROWER } else { ONLY_FLASH }
}

/// W-1 (Я1): все кошельки списка заняты своей операцией в полёте (паузы и Halted не считаются). Ошибок нет.
pub fn all_busy(core: &Core, v: &VenueId, list: &[String]) -> bool {
    !list.is_empty() && list.iter().all(|w| in_flight(core, v, w))
}

/// Почему кандидат не идёт сейчас.
pub enum Skip {
    /// Этот кандидат — пропуск (пул занят), следующий кандидат.
    Next(String),
    /// Свободных кошельков нет — выход из прохода (оставшиеся ждут W5).
    Stop(String),
}

/// W0 + W1: пулы кандидата не заняты и есть свободный кошелёк (первый по порядку). Принимает: ядро, площадку, цикл,
/// список. Возвращает: кошелёк. Ошибки: Skip.
pub fn pick_for(
    core: &Core,
    v: &VenueId,
    c: &DexCycle,
    list: &[String],
) -> Result<DexAccountId, Skip> {
    let pools = pools_of(c);
    {
        let b = lk(&core.inner.cycles.busy.0);
        if pools
            .iter()
            .any(|p| b.pools.contains_key(&(v.clone(), p.clone())))
        {
            return Err(Skip::Next(POOL_BUSY.to_string()));
        }
    }
    let flash = c.flash.is_some();
    if !list.iter().any(|w| fits(core, v, w, flash)) {
        return Err(Skip::Next(mode_why(flash).to_string()));
    }
    if let Some(w) = list.iter().find(|w| fits(core, v, w, flash) && free(core, v, w, flash)) {
        return Ok(DexAccountId(w.clone()));
    }
    // Суд Р6: ни один кошелёк не в полёте — значит, все на паузе / очередь остановлена / нет заёмщика: в журнал —
    // настоящая причина (risk::can_open_as кошелька), а не «все заняты».
    if list.iter().any(|w| in_flight(core, v, w)) {
        return Err(Skip::Stop(ALL_BUSY.to_string()));
    }
    let why = match super::cycle_plan::direction(core, c) {
        Ok(d) => list.iter().find_map(|w| {
            let w = Some(DexAccountId(w.clone()));
            super::risk::can_open_as(core, &d, w).err()
        }),
        Err(e) => Some(e),
    };
    Err(Skip::Stop(why.unwrap_or_else(|| NO_BORROWER.to_string())))
}

/// Суд С-8-2 (Н-3): следующий свободный подходящий по режиму кошелёк списка, кроме испробованных `tried`. Ошибок нет.
pub fn pick_except(core: &Core, v: &VenueId, c: &DexCycle, list: &[String], tried: &[String]) -> Option<DexAccountId> {
    let flash = c.flash.is_some();
    list.iter()
        .find(|w| !tried.contains(w) && fits(core, v, w, flash) && free(core, v, w, flash))
        .map(|w| DexAccountId(w.clone()))
}

/// Причина: режим займа, ни у одного кошелька списка нет допущенного заёмщика.
pub const NO_BORROWER: &str = "ни у одного кошелька DEX ↔ DEX нет допущенного заёмщика FlashCycle — займа нет";
/// З3: сигнал режима кошелька, а у всех кошельков списка допущен заёмщик — им только сигналы займа.
pub const ONLY_FLASH: &str = "у всех кошельков DEX ↔ DEX допущен заёмщик FlashCycle — им только сигналы займа (З3)";

