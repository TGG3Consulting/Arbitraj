//! Файл: venues/bsc_dex/quote/ledger_cash.rs
//! Что делает: решение 580 — касса держателя RouterLedger в пути (одно правило, Б5): Σ выплат (держатель, токен) по всем
//! путям ≤ касса снимка + Σ зачётов (держатель, токен) от более ранних хопов ТОГО ЖЕ пути. Между долями сплита зачёта
//! нет. Источник — только cash снимка (потолок хопа cap бюджет не читает): цикл — потолок последней ноги cash + вход и
//! бюджет cash + зачёт входа — одна величина с двух сторон; сплит — вторая доля видит cap − out1 (потолок хопа), бюджет
//! считает out1 + out2 ≤ cash — без двойного счёта. Пары одного держателя с разных блоков — минимум cash (Н7, Р2-3:
//! гипотеза, последняя линия — eth_simulateV1 перед отправкой).
//! Предпроход цикла (cycle.rs eval, до развилки cycle_reuse): первая и последняя ноги — Ledger одного держателя, вход
//! первой = выход последней → потолок последней ноги = cash + вход цикла (Router02 `_transferIn` кладёт вход в кассу до
//! выплаты последнего хопа той же транзакции; cash не меняется).
//! Кто вызывает: quote/temple_budget.rs (check, shared — места вызова прежние: route_calc, graph_seq, graph_split),
//! quote/cycle.rs (cycle_cap).
//! От чего зависит: quote/path.rs (Path, Hop), quote/route_calc.rs (Leg), num.rs, core/types/pool_ledger.rs.
//! Настройки: нет.

use std::collections::HashMap;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{PoolState, pool_ledger::LedgerState};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::num;
use super::path::Path;
use super::route_calc::Leg;

/// Состояние Ledger и индекс стороны выхода хопа. Ошибок нет.
fn of(state: &PoolState, token0: Address, token_in: Address) -> Option<(&LedgerState, usize)> {
    let PoolState::Ledger(s) = state else { return None };
    Some((s, LedgerState::out_side(token_in == token0)))
}

/// Общий ресурс сплита (graph_split partners): два хопа Ledger с одним (держатель, токен выхода). Ошибок нет.
pub(super) fn shared(a: &Leg, b: &Leg) -> bool {
    let key = |l: &Leg| of(&l.entry.pool.state, l.entry.pool.token0, l.token_in).map(|(s, _)| (s.holder, l.token_out));
    key(a).is_some_and(|k| key(b) == Some(k))
}

/// Выплата хопа: (держатель, токен выхода) → (касса снимка, сумма). Зачёт: (держатель, токен входа) → сумма.
type Key = (Address, Address);

/// Правило кассы по путям (см. шапку). Принимает: пути по порядку исполнения. Возвращает: true — касса покрывает.
/// Ошибок нет (переполнение — не покрывает).
pub fn fits(paths: &[&Path]) -> bool {
    // (держатель, токен) → (минимум кассы, выплаты без покрытия зачётом).
    let mut groups: HashMap<Key, (U256, U256)> = HashMap::new();
    for p in paths {
        let mut credit: HashMap<Key, U256> = HashMap::new();
        for h in &p.hops {
            let Some((s, o)) = of(&h.entry.pool.state, h.entry.pool.token0, h.token_in) else { continue };
            let key = (s.holder, h.token_out);
            let g = groups.entry(key).or_insert((s.cash[o], U256::ZERO));
            g.0 = g.0.min(s.cash[o]);
            let out = h.swapped.amount_out;
            let have = credit.entry(key).or_default();
            let covered = out.min(*have);
            *have -= covered;
            let Some(total) = g.1.checked_add(out - covered) else { return false };
            g.1 = total;
            let Some(c) = credit.entry((s.holder, h.token_in)).or_default().checked_add(h.swapped.amount_in) else {
                return false;
            };
            credit.insert((s.holder, h.token_in), c);
        }
    }
    groups.values().all(|(cash, spent)| spent <= cash)
}

/// Проверка маршрута (temple_budget::check). Ошибки: NoRoute — выплаты держателя больше его кассы.
pub(super) fn check(ctx: &Ctx, paths: &[&Path]) -> GatewayResult<()> {
    if fits(paths) {
        return Ok(());
    }
    Err(ctx.err(
        ErrorCode::NoRoute,
        "RouterLedger: сумма выплат держателя по маршруту больше его кассы на блоке снимка",
    ))
}

/// Предпроход цикла (см. шапку). Принимает: ноги цикла, вход базовой монеты. Возвращает: ноги с потолком последней ноги
/// cash + вход; None — условие не выполнено (ноги без изменений). Ошибок нет.
pub(super) fn cycle_cap(legs: &[Leg], input: Decimal) -> Option<Vec<Leg>> {
    let (first, last) = (legs.first()?, legs.last()?);
    if legs.len() < 2 || first.token_in != last.token_out {
        return None;
    }
    let (a, _) = of(&first.entry.pool.state, first.entry.pool.token0, first.token_in)?;
    let (z, o) = of(&last.entry.pool.state, last.entry.pool.token0, last.token_in)?;
    if a.holder != z.holder {
        return None;
    }
    let units = num::to_units(input, first.dec_in)?;
    let mut next = z.clone();
    next.cap[o] = z.cash[o].checked_add(units)?;
    let mut out = legs.to_vec();
    out.last_mut()?.entry.pool.state = PoolState::Ledger(Box::new(next));
    Some(out)
}
