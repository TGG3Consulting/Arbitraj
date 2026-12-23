//! Файл: core/cycle_loan_wallet.rs
//! Что делает: решение 579, этап 4 (К-1 критики записей; решение 573) — выбор кошелька кругу, когда у кошельков списка
//! «DEX ↔ DEX» заёмщики РАЗНЫХ версий (переход v5 → v7). Раньше займ брал первый свободный кошелёк с заёмщиком
//! (cycle_wallets.rs pick_for), площадка отказывала его версии («кредитор не принят записью»), другой не пробовался. Теперь
//! в режиме займа кошелёк, для чьей версии кредитор сигнала не принят, пропускается; остальное решает прежний pick_for на
//! оставшихся по порядку списка:
//! - подходящего нет — пропуск кандидата с причиной: имя кошелька, версия его заёмщика, ответ площадки;
//! - подходящие есть, но заняты или на паузе, а не подходящий кошелёк свободен — пропуск этого кандидата (следующему, у
//!   другого кредитора, свободный кошелёк может подойти), а не выход из прохода; свободных нет совсем — как в pick_for;
//! - режим кошелька, одна версия на всех или один заёмщик — прежний pick_for без вопросов площадке.
//!
//! Правило приёмки ядро не знает: спрашивает вид площадки на кошелёк (for_account → lender_refusal), ответ — из памяти.
//! Кто вызывает: core/cycle_watch.rs (проход, кошельков больше одного).
//! От чего зависит: cycle_wallets.rs (pick_for, free, borrower_ok), settings/accounts (версия заёмщика, имя кошелька), шлюз.
//! Настройки: нет.

use crate::core::types::{DexAccountId, DexCycle, VenueId};

use super::cycle_wallets::{Skip, borrower_ok, free, pick_for};
use super::engine::Core;

/// Что делает: версия допущенного заёмщика кошелька. None — заёмщика нет. Ошибок нет.
fn version(core: &Core, v: &VenueId, w: &str) -> Option<String> {
    let acc = core.inner.deps.settings.accounts();
    acc.flash_admitted(&v.0, Some(w), |f| f.and_then(|f| f.version.clone()))
}

/// Что делает: кошелёк кругу (см. шапку). Принимает: ядро, площадку, круг, список. Возвращает: кошелёк. Ошибки: Skip.
pub async fn pick(core: &Core, v: &VenueId, c: &DexCycle, list: &[String]) -> Result<DexAccountId, Skip> {
    let Some(loan) = &c.flash else { return pick_for(core, v, c, list) };
    let mut versions: Vec<String> = list.iter().filter_map(|w| version(core, v, w)).collect();
    versions.sort();
    versions.dedup();
    if versions.len() < 2 {
        return pick_for(core, v, c, list);
    }
    let deps = &core.inner.deps;
    let venue = deps.gw.get(v).await.map_err(|e| Skip::Next(e.message))?;
    let (mut fit, mut out, mut why) = (Vec::new(), Vec::new(), Vec::new());
    for w in list {
        let no = version(core, v, w).and_then(|ver| {
            let no = match venue.for_account(&DexAccountId(w.clone())) {
                Ok(x) => x.lender_refusal(&loan.lender),
                Err(e) => Some(e.message),
            };
            no.map(|t| (ver, t))
        });
        match no {
            None => fit.push(w.clone()),
            Some((ver, t)) => {
                let name = deps.settings.accounts().wallet(w).map_or_else(|| w.clone(), |x| x.name);
                why.push(format!("«{name}» (заёмщик {ver}): {t}"));
                out.push(w);
            }
        }
    }
    let why = format!("займ у {}: кошелёк {}", loan.lender, why.join("; "));
    if !fit.iter().any(|w| borrower_ok(core, v, w)) {
        return Err(Skip::Next(why));
    }
    match pick_for(core, v, c, &fit) {
        Err(Skip::Stop(t)) if out.iter().any(|w| free(core, v, w, true)) => Err(Skip::Next(format!("{t}; {why}"))),
        r => r,
    }
}
