//! Файл: core/cycle_launch.rs
//! Что делает: решение 573 (Ю1, Я2, К4; W3–W5 design 4.11 п. 3) — запуск сделки цикла при X > 1 кошельках (вынесено из
//! cycle_wallets.rs): W3 — под замком повтор проверки «кошелёк свободен, пулы не заняты», занять кошелёк и пулы
//! (защитник Claim), tokio::spawn сделки с oneshot «отправка началась»; W4 — проход ждёт одно из двух: итог задачи
//! раньше сигнала (отказ до принятой подачи — следующий кандидат) или сигнал (есть ещё свободный кошелёк — следующий
//! кандидат, сделка живёт в задаче; нет — ждать итога, как X = 1); W5 — защитник снимает занятость при любом выходе
//! задачи (итог, отказ, паника) и будит площадку (cycles.changed, толчки сливаются).
//! Кто вызывает: core/cycle_watch.rs (launch; spawn — там же), core/proceeds_convert.rs (claim обмена).
//! От чего зависит: cycle_wallets.rs (память Busy, free, pools_of, причины), cycle_deal.rs (Outcome), cycle_plan.rs.
//! Настройки: нет.

use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::core::types::VenueId;

use super::cycle_deal::Outcome;
use super::cycle_plan::CyclePlan;
use super::cycle_wallets::{ALL_BUSY, POOL_BUSY, free, pools_of};
use super::engine::{Core, lk};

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

/// Что делает: суд Р2 — добавить к занятости пулы маршрута обмена выручки (известны после котировки), если ни один не
/// занят. Принимает: защитник обмена, пулы. Возвращает: true — заняты этим защитником; false — какой-то пул в идущей
/// сделке (обмен копится до следующего прохода). Ошибок нет.
pub fn add_pools(g: &mut Claim, pools: Vec<String>) -> bool {
    let mut b = lk(&g.core.inner.cycles.busy.0);
    if pools.iter().any(|p| b.pools.contains_key(&(g.venue.clone(), p.clone()))) {
        return false;
    }
    for p in &pools {
        b.pools.insert((g.venue.clone(), p.clone()), g.wallet.clone());
    }
    drop(b);
    g.pools.extend(pools);
    true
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
