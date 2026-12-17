//! Файл: core/cycle_wallets.rs
//! Что делает: решение 573 (требование Тиграна 17.12.2026; Ю1, Я1–Я3, Н23) — X кошельков направления «DEX ↔ DEX» сети:
//! единственный владелец памяти «кошелёк занят» и «занятые пулы» площадки. Кошелёк списка свободен для новой сделки
//! цикла, если одновременно: (1) у него нет своей операции в полёте — в памяти нет сделки цикла / обмена выручки (ставится
//! синхронно до tokio::spawn, снимается защитником Claim с Drop), и по последнему событию очереди nonce записи нет (Н23)
//! или она Free без overdue (Busy, Halted, overdue — не свободен); (2) нет паузы кошелька (сверка, «N откатов циклов
//! подряд», «исход неизвестен» — Risk.wallet_paused / wallet_outcome); (3) в режиме займа — у кошелька допущен свой
//! заёмщик (borrower_ok). Открытые сделки кошелька (Halted, CEX↔DEX) не участвуют (Я3); монета — замок coin_ride, как
//! раньше. Правило конфликта по пулам: пулы шагов и (кредитор, база) займа всех сделок в полёте + пулы обменов выручки;
//! вторая сделка через тот же пул в том же окне не начинается (откатилась бы и сожгла газ), тот же цикл (тот же ключ =
//! те же пулы) дважды не начнётся.
//! Один кошелёк в списке (X = 1) — этот файл проходом не используется: проход идёт прежним путём (cycle_watch.rs), поведение
//! побайтно как раньше (F90). Кошельков больше одного — launch: W3 (повтор проверки под замком, занять кошелёк и пулы,
//! spawn сделки), W4 (ждать сигнала «отправка началась» или итога; после сигнала есть свободный — проход идёт дальше,
//! нет — ждёт итога), W5 (защитник снимает «занят» и будит площадку).
//! Кто вызывает: core/cycle_watch.rs (all_busy, pick_for, launch), core/cycle_deal.rs (multi, in_list),
//! core/cycle_risk.rs (borrower_ok), core/proceeds_convert.rs (claim обмена).
//! От чего зависит: engine.rs (рынок — очереди кошельков, риск — паузы), wallet_pause.rs, cycle_state.rs, cycle_deal.rs
//! (Outcome), cycle_plan.rs (CyclePlan), settings/accounts (list_at).
//! Настройки: нет (список — экран «Маппинг кошельков»).

use std::collections::HashMap;
use std::sync::Mutex;

use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::core::types::{DexAccountId, DexCycle, VenueId, WalletQueueState};
use crate::settings::accounts::ROW_DEX_DEX;

use super::cycle_deal::Outcome;
use super::cycle_plan::CyclePlan;
use super::engine::{Core, lk};

/// Память занятости: (площадка, кошелёк) → что идёт; (площадка, пул) → кошелёк.
#[derive(Default)]
pub struct Busy(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    wallets: HashMap<(VenueId, String), &'static str>,
    pools: HashMap<(VenueId, String), String>,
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
    list(core, v).iter().any(|x| *x == w.0)
}

/// Режим займа: у кошелька допущен свой заёмщик FlashCycle (заёмщик записан после «Проверить подключение» и кошелёк не
/// привязан к строкам бирж — Б3). Стык этапа 6 (dexdex/6-flash-exec, запись кошелька): до неё поля заёмщика в записи
/// кошелька нет ни у кого — ответ «не допущен» (циклы с займом не идут; режим кошелька — как раньше). Ошибок нет.
pub fn borrower_ok(core: &Core, v: &VenueId, wallet: &str) -> bool {
    let _ = (core, v, wallet);
    false
}

/// Пулы цикла для правила конфликта: пулы шагов и (кредитор, база) займа. Ошибок нет.
pub fn pools_of(c: &DexCycle) -> Vec<String> {
    let mut out: Vec<String> = c.hops.iter().map(|h| format!("{:?}", h.pool)).collect();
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
    list.iter()
        .find(|w| free(core, v, w, flash))
        .map(|w| DexAccountId(w.clone()))
        .ok_or_else(|| Skip::Stop(ALL_BUSY.to_string()))
}

/// Защитник «кошелёк и пулы заняты»: снимает занятость при любом выходе (итог, отказ, паника) и будит площадку (W5).
pub struct Claim {
    core: Core,
    venue: VenueId,
    wallet: String,
    pools: Vec<String>,
}

/// Что делает: занять кошелёк и пулы под замком, если кошелёк ещё свободен и пулы не заняты (W3, Г37). Принимает: ядро,
/// площадку, кошелёк, пулы, что идёт («цикл» / «обмен»). Возвращает: защитник или None — занято. Ошибок нет.
pub fn claim(
    core: &Core,
    v: &VenueId,
    w: &str,
    pools: Vec<String>,
    what: &'static str,
) -> Option<Claim> {
    let mut b = lk(&core.inner.cycles.busy.0);
    let wk = (v.clone(), w.to_string());
    if b.wallets.contains_key(&wk)
        || pools
            .iter()
            .any(|p| b.pools.contains_key(&(v.clone(), p.clone())))
    {
        return None;
    }
    b.wallets.insert(wk, what);
    for p in &pools {
        b.pools.insert((v.clone(), p.clone()), w.to_string());
    }
    let (venue, wallet) = (v.clone(), w.to_string());
    Some(Claim {
        core: core.clone(),
        venue,
        wallet,
        pools,
    })
}

impl Drop for Claim {
    fn drop(&mut self) {
        {
            let mut b = lk(&self.core.inner.cycles.busy.0);
            b.wallets.remove(&(self.venue.clone(), self.wallet.clone()));
            for p in &self.pools {
                b.pools.remove(&(self.venue.clone(), p.clone()));
            }
        }
        self.core.inner.cycles.changed(&self.venue);
    }
}

/// Что делает: W3–W4 для X > 1 (см. шапку). Принимает: ядро, план (кошелёк — plan.account), список кошельков, запуск
/// сделки в задаче (cycle_watch.rs: cycle_deal с сигналом). Возвращает: None — сделка в полёте, есть свободный кошелёк
/// (следующий кандидат); Some(итог) — как у сделки X = 1 (Refused / Busy — следующий кандидат, Done — выход). Ошибок нет.
pub async fn launch(
    core: &Core,
    plan: CyclePlan,
    list: &[String],
    spawn: impl FnOnce(Core, CyclePlan, oneshot::Sender<()>, Claim) -> JoinHandle<Outcome>,
) -> Option<Outcome> {
    let v = plan.cycle.venue.clone();
    let w = plan.account.0.clone();
    let flash = plan.cycle.flash.is_some();
    if !free(core, &v, &w, flash) {
        return Some(Outcome::Refused(ALL_BUSY.to_string()));
    }
    let Some(g) = claim(core, &v, &w, pools_of(&plan.cycle), "цикл") else {
        return Some(Outcome::Refused(POOL_BUSY.to_string()));
    };
    let (tx, rx) = oneshot::channel();
    let mut job = spawn(core.clone(), plan, tx, g);
    tokio::select! {
        biased;
        r = &mut job => return Some(r.unwrap_or_else(|e| Outcome::Refused(format!("задача сделки цикла упала: {e}")))),
        s = rx => if s.is_err() {
            // Сигнал не придёт (задача кончилась без принятой подачи) — итог задачи.
            return Some(job.await.unwrap_or_else(|e| Outcome::Refused(format!("задача сделки цикла упала: {e}"))));
        },
    }
    if list.iter().any(|x| free(core, &v, x, flash)) {
        return None;
    }
    Some(
        job.await
            .unwrap_or_else(|e| Outcome::Refused(format!("задача сделки цикла упала: {e}"))),
    )
}
