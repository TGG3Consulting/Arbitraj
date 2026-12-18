//! Файл: core/credit_snap.rs
//! Что делает: решение 524 — почему снимок посторонних (credit_base.rs) не записан, и тревога по смене состояния.
//! - NoSnap: locked > 0 на торговом счёте (монеты вывода у биржи, ордер, маржа — чьи, не доказано), неоднозначно
//!   (сделки в пути, продажа с неизвестным исходом, учёт сдвинулся, баланс не прочитан), через счёт уходят выводы,
//!   засчитанные по блокчейну и ещё не закрытые биржей (chain_open.rs), ответ баланса после принятия вывода (Late).
//! - snapshot_of: снимок пишется только при locked = 0 (правило И2).
//! - edge: тревога по фронту (базовое поведение, без настройки; критика К2): снимок перестал писаться из-за locked на
//!   (биржа, монета) — одно уведомление deal.no_snapshot_locked и Warn core.credit_fact; снова записан — Info.
//!
//! Кто вызывает: credit_base.rs (start, read), credit_return_base.rs (before_return), credit_fact.rs (on_credit).
//! От чего зависит: chain_open.rs (Seen), coin_account.rs, deps.rs (журнал, уведомления).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use rust_decimal::Decimal;

use crate::core::coin_key::CoinKey;
use crate::core::types::{Asset, VenueId};
use crate::storage::journal::Level;

use super::chain_open::Seen;
use super::engine::Core;

/// Почему снимка нет.
#[derive(Debug, Clone, PartialEq)]
pub enum NoSnap {
    /// На торговом счёте locked этой монеты.
    Locked(Decimal),
    /// Неоднозначно: сделки в пути, продажа с неизвестным исходом, учёт сдвинулся, баланс не прочитан.
    Ambiguous,
    /// Через счёт уходят выводы, засчитанные по блокчейну, биржа их ещё не закрыла (решение 524).
    ChainOpen(Vec<Seen>),
    /// Ответ баланса пришёл после принятия вывода.
    Late,
}

impl NoSnap {
    /// Что делает: причина словами. Принимает: тикер. Возвращает: текст. Ошибок нет.
    pub fn text(&self, ticker: &str) -> String {
        match self {
            NoSnap::Locked(x) => format!("locked {x} {ticker} на торговом счёте"),
            NoSnap::Ambiguous => {
                "неоднозначно (в пути, продажа с неизвестным исходом, учёт сдвинулся или баланс не прочитан)".into()
            }
            NoSnap::ChainOpen(v) => format!(
                "через счёт уходят выводы {}, биржа их ещё не закрыла",
                v.iter()
                    .map(|s| format!(
                        "{}: {} {} (сделка {}, срок записи до {})",
                        s.venue_ref,
                        s.qty,
                        s.ticker,
                        s.deal,
                        s.until.format("%H:%M:%S UTC")
                    ))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
            NoSnap::Late => "ответ баланса пришёл после принятия вывода".into(),
        }
    }
}

/// Что делает: снимок посторонних из чтения (посторонние, locked): только при locked = 0. Принимает: итог чтения.
/// Возвращает: посторонние или причина. Ошибок нет.
pub fn snapshot_of(r: Result<(Decimal, Decimal), NoSnap>) -> Result<Decimal, NoSnap> {
    let (outsiders, locked) = r?;
    if locked.is_zero() {
        Ok(outsiders)
    } else {
        Err(NoSnap::Locked(locked))
    }
}

/// (биржа, монета) → снимок сейчас не пишется из-за locked.
static LOCKED: LazyLock<Mutex<HashMap<(VenueId, CoinKey), bool>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Что делает: смена состояния (чистая): Some(true) — стал locked, Some(false) — снова записан, None — без смены.
/// Принимает: прежнее состояние, итог. Ошибок нет.
pub fn turn(was: bool, r: &Result<Decimal, NoSnap>) -> Option<bool> {
    match r {
        Err(NoSnap::Locked(_)) if !was => Some(true),
        Ok(_) if was => Some(false),
        _ => None,
    }
}

/// Что делает: тревога по фронту (шапка). Вызывается из фоновой задачи снимка, путь сделки не ждёт. Принимает: ядро,
/// сделку, биржу, монету, итог. Ошибок нет.
pub async fn edge(core: &Core, deal: &str, to: &VenueId, a: &Asset, r: &Result<Decimal, NoSnap>) {
    let key = (to.clone(), super::coin_account::key(to, a));
    let now = {
        let mut m = LOCKED.lock().unwrap_or_else(|p| p.into_inner());
        let was = m.get(&key).copied().unwrap_or(false);
        let t = turn(was, r);
        if let Some(x) = t {
            m.insert(key, x);
        }
        t
    };
    let deps = &core.inner.deps;
    match (now, r) {
        (Some(true), Err(w)) => {
            let text = format!(
                "{}/{}: снимок посторонних не пишется — {} (лимитный ордер, маржа или вывод в пути?). Доли — не выше \
                 записи × (1 − ожидаемое удержание); первая сделка {deal}",
                to.0,
                a.ticker,
                w.text(&a.ticker)
            );
            deps.log(
                Level::Warn,
                "core.credit_fact",
                Some(&to.0),
                text.clone(),
                None,
            )
            .await;
            Box::pin(deps.notify("deal.no_snapshot_locked", Some(&to.0), &text)).await;
        }
        (Some(false), _) => {
            let text = format!(
                "{}/{}: снимок посторонних снова пишется (сделка {deal})",
                to.0, a.ticker
            );
            deps.log(Level::Info, "core.credit_fact", Some(&to.0), text, None)
                .await;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{credit_base, credit_split, remain_others::Others};

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    /// Числа журнала ZIG 14.12.2026 (MEXC: 5339.94, 2114.29, 3300, 7454, 8167) — входы чистых функций: открытые
    /// выводы в реестре — снимка нет при любом факте; без снимка доля записи 3300 > 0 и не выше записи (cap).
    #[test]
    fn zig_chain_open_gives_no_snapshot_and_share_is_capped() {
        let seen = |r: &str, q: &str| Seen {
            deal: "ZIG".into(),
            venue_ref: r.into(),
            qty: d(q),
            ticker: "ZIG".into(),
            until: chrono::Utc::now(),
        };
        let o = Others {
            chain_open: vec![seen("a", "3300"), seen("b", "2114.29")],
            ..Default::default()
        };
        for fact in ["8167", "7454", "5339.94"] {
            assert_eq!(credit_base::outsider_of(d(fact), &o, Decimal::ZERO), None);
        }
        for (fact, want) in [("3300", d("3300")), ("8167", d("3300"))] {
            let s = credit_split::split(&credit_split::Input {
                fact: d(fact),
                confirmed: Decimal::ZERO,
                pending: vec![credit_split::Pending {
                    id: "ZIG".into(),
                    record: d("3300"),
                    outsider: None,
                    seen: None,
                }],
                unclear: false,
                hold_pct: Decimal::ZERO,
                tol_pct: Decimal::ZERO,
            });
            assert_eq!(s.share_of("ZIG"), Some(want));
            assert!(!s.measurable);
        }
    }

    /// Тревога по фронту: одно событие на переход в locked и одно — обратно.
    #[test]
    fn edge_turns_once() {
        let l = Err(NoSnap::Locked(d("2114.29")));
        assert_eq!(turn(false, &l), Some(true));
        assert_eq!(turn(true, &l), None);
        assert_eq!(turn(true, &Err(NoSnap::Ambiguous)), None);
        assert_eq!(turn(true, &Ok(d("0"))), Some(false));
        assert_eq!(turn(false, &Ok(d("0"))), None);
    }
}
