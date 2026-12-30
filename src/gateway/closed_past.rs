//! Файл: gateway/closed_past.rs
//! Что делает: решение 670 — прежние невошедшие попытки закрытой продажи сделки в Ethereum: после перестройки цепи любая могла войти.
//! По ним её засчитывают (venues/bsc_dex/closed/sale.rs, core/closed_late.rs) — один раз: засчитанная (settled) забыта и не
//! возвращается, иначе продажа остатка нашла бы её снова и засчитала второй раз.
//!
//! Память процесса. После перезапуска попытки возвращает closed/watch.rs resume, а засчитанные — core/closed_late.rs loaded.
//! Кто вызывает: venues/bsc_dex/closed/{sale, watch, watch_wallet}.rs, core/closed_late.rs, gateway/closed_sale.rs (clear).
//! От чего зависит: core/types, gateway/pending.rs. Настроек нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alloy_primitives::B256;

use super::pending::PendingRef;
use crate::core::types::TradeRequest;

/// Невошедшая попытка: чем её найти, если блок перестроят.
#[derive(Debug, Clone)]
pub struct Past {
    pub hash: B256,
    pub nonce: u64,
    pub req: TradeRequest,
    pub pend: PendingRef,
}

/// Сделка: когда к ней обращались, её попытки и засчитанные ей транзакции.
struct Row {
    seen: Instant,
    past: Vec<Past>,
    settled: Vec<B256>,
}

/// Без обращений дольше — запись убирается: блок попытки давно окончателен.
const KEEP: Duration = Duration::from_secs(86_400);

static ROWS: LazyLock<Mutex<HashMap<String, Row>>> = LazyLock::new(Default::default);

fn rows() -> MutexGuard<'static, HashMap<String, Row>> {
    ROWS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Меняет запись сделки (нет — новая).
fn with(deal: &str, change: impl FnOnce(&mut Row)) {
    let mut m = rows();
    m.retain(|_, r| r.seen.elapsed() < KEEP);
    let r = m.entry(deal.into()).or_insert_with(|| Row { seen: Instant::now(), past: Vec::new(), settled: Vec::new() });
    r.seen = Instant::now();
    change(r);
}

/// Запомнить невошедшую попытку. Повтор той же и уже засчитанная ничего не меняют. Ошибок нет.
pub fn remember(deal: &str, p: Past) {
    with(deal, |r| {
        if !r.settled.contains(&p.hash) && !r.past.iter().any(|x| x.hash == p.hash) {
            r.past.push(p);
        }
    });
}

/// Попытка войти уже не может: её блок окончателен. Ошибок нет.
pub fn forget(deal: &str, hash: B256) {
    if let Some(r) = rows().get_mut(deal) {
        r.past.retain(|x| x.hash != hash);
    }
}

/// Транзакция засчитана сделке. Ошибок нет.
pub fn settled(deal: &str, hash: B256) {
    with(deal, |r| {
        r.past.retain(|x| x.hash != hash);
        if !r.settled.contains(&hash) {
            r.settled.push(hash);
        }
    });
}

/// Продажа вошла: прежних попыток больше нет, засчитанные помнятся. Ошибок нет.
pub fn clear(deal: &str) {
    if let Some(r) = rows().get_mut(deal) {
        r.past.clear();
    }
}

/// Прежние попытки продажи сделки. Ошибок нет.
pub fn past(deal: &str) -> Vec<Past> {
    rows().get(deal).map(|r| r.past.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;

    use super::*;
    use crate::core::types::{Asset, Side, VenueId};

    fn attempt(n: u8) -> Past {
        let asset = Asset { chain: None, ticker: "DMTR".into(), contract: None };
        let req = TradeRequest {
            venue: VenueId("eth_dex".into()),
            asset,
            side: Side::Sell,
            qty: Decimal::ONE,
            worst_price: crate::core::types::OwnPx::new(Decimal::ONE),
            deal_id: "д670-прежние".into(),
            route: None,
            exit_position: true,
            remeasure: None,
            cash: crate::core::types::Cash::Base,
            client_id: None,
        };
        Past { hash: B256::repeat_byte(n), nonce: n.into(), req, pend: PendingRef::default() }
    }

    #[test]
    fn a_settled_attempt_never_comes_back() {
        let d = "д670-прежние";
        let known = || past(d).iter().map(|p| p.nonce).collect::<Vec<_>>();
        for n in [1, 2, 3, 2] {
            remember(d, attempt(n));
        }
        assert_eq!(known(), [1, 2, 3]);
        settled(d, B256::repeat_byte(2));
        forget(d, B256::repeat_byte(3));
        assert_eq!(known(), [1]);
        // Наблюдение после перезапуска вернуло все три.
        for n in [1, 2, 3] {
            remember(d, attempt(n));
        }
        assert_eq!(known(), [1, 3]);
        clear(d);
        remember(d, attempt(2));
        assert!(known().is_empty());
    }
}
