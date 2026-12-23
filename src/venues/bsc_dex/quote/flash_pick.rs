//! Файл: venues/bsc_dex/quote/flash_pick.rs
//! Что делает: решение 566 (проект 4.4 «Выбор», И4, F7, Г15) — выбор кредитора займа цикла: кандидаты — строки
//! dex_dex.lenders с прочитанным предложением (книга quote/flash_book.rs) → исключить кредиторов, чей контракт вызывают
//! шаги цикла (адрес шага исполнителя entry::fits(…).1, адрес пула и хранилище шага executor/step_vault.rs relock каждой
//! ноги — И4: Balancer V2 BAL#400, V4 AlreadyUnlocked, Infinity LockerAlreadySet; Balancer V3 второй раз пускает) и
//! уже откативших пробу S6 в этой сделке (F7: один раз на кредитора) → доступно ≥ суммы займа → наименьшая комиссия
//! (округление вверх, как берёт кредитор), при равенстве — порядок строк.
//! Нет ни одного — причина «нет кредитора: …» по каждой строке.
//! Кто вызывает: exec/cycle_flash.rs (S4 — на голове), venue_flash.rs (сигнал / котировка этапа 5).
//! От чего зависит: quote/flash_book.rs, exec/flash/mod.rs, exec/executor/{entry (fits), step_vault}.rs,
//! quote/route_calc.rs (Leg).
//! Настройки: нет своих (dex_dex.lenders — через книгу, dex.vault — через step_vault.rs).

use alloy_primitives::{Address, U256};

use super::super::ctx::Ctx;
use super::super::exec::executor::{entry, step_vault};
use super::super::exec::flash::Lender;
use super::flash_book::Row;
use super::route_calc::Leg;

/// Выбранный кредитор и комиссия за сумму займа (единицы токена базы).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pick {
    pub lender: Lender,
    pub fee: U256,
    pub available: U256,
}

/// Что делает: адреса контрактов, которые вызывают шаги цикла (И4): шаг исполнителя, пул и хранилище каждой ноги (v7-1
/// критики: пул Infinity или Balancer V2 — не сам Vault, а шаг зовёт Vault). Ошибок нет.
pub fn busy(ctx: &Ctx, legs: &[Leg]) -> Vec<Address> {
    let mut out = Vec::with_capacity(legs.len() * 3);
    for l in legs {
        out.push(l.entry.pool.reference.address());
        if let Ok((_, a)) = entry::fits(ctx, &l.entry) {
            out.push(a);
        }
        out.extend(step_vault::relock(ctx, &l.entry));
    }
    out
}

/// Что делает: решение 603 — пределы («доступно») принятых кредиторов: строка прочитана, контракт не занят шагами цикла.
/// Принимает: книгу, занятые адреса. Возвращает: ненулевые суммы по возрастанию без повторов. Ошибок нет.
pub fn limits(rows: &[Row], busy: &[Address]) -> Vec<U256> {
    let free = rows.iter().filter(|(l, _)| !busy.contains(&l.address));
    let mut out: Vec<U256> = free.filter_map(|(_, o)| Some(o.as_ref().ok()?.available)).collect();
    out.retain(|v| !v.is_zero());
    out.sort_unstable();
    out.dedup();
    out
}

/// Что делает: выбор (см. шапку). Принимает: книгу, сумму займа, занятые шагами адреса, кредиторов, уже откативших пробу.
/// Возвращает: Pick. Ошибки (текст): «нет кредитора: …» с причиной по каждой строке.
pub fn pick(rows: &[Row], amount: U256, busy: &[Address], tried: &[Lender]) -> Result<Pick, String> {
    let mut best: Option<Pick> = None;
    let mut why = Vec::new();
    for (l, offer) in rows {
        let skip = if busy.contains(&l.address) {
            Some("его контракт вызывает шаг цикла".to_string())
        } else if tried.contains(l) {
            Some("проба займа у него откатилась".to_string())
        } else {
            match offer {
                Err(e) => Some(e.clone()),
                Ok(o) if o.available < amount => Some(format!("доступно {} < займа {amount}", o.available)),
                Ok(_) => None,
            }
        };
        if let Some(w) = skip {
            why.push(format!("{} — {w}", l.label()));
            continue;
        }
        let Ok(o) = offer else { continue };
        let fee = o.fee.of(amount);
        if best.is_none_or(|b| fee < b.fee) {
            best = Some(Pick { lender: *l, fee, available: o.available });
        }
    }
    best.ok_or_else(|| {
        if why.is_empty() {
            "нет кредитора: dex_dex.lenders пуст".to_string()
        } else {
            format!("нет кредитора: {}", why.join("; "))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::flash_book::{Fee, Offer};
    use super::*;
    use crate::venues::bsc_dex::exec::flash::Kind;

    /// И4, F7: занятый шагом и откативший пробу исключаются; мало ликвидности — нет; наименьшая комиссия, при равенстве —
    /// порядок строк.
    #[test]
    fn picks_cheapest_free_lender() {
        let l = |k, b| Lender { kind: k, address: Address::repeat_byte(b) };
        let (aave, v4, morpho) = (l(Kind::AaveV3, 1), l(Kind::UniswapV4, 2), l(Kind::MorphoBlue, 3));
        let ok = |a: u64, fee| Ok(Offer { available: U256::from(a), fee });
        let rows = vec![(aave, ok(1000, Fee::Bps(5))), (v4, ok(1000, Fee::Zero)), (morpho, ok(1000, Fee::Zero))];
        let amt = U256::from(500u64);
        assert_eq!(pick(&rows, amt, &[], &[]).unwrap().lender, v4);
        assert_eq!(pick(&rows, amt, &[v4.address], &[]).unwrap().lender, morpho);
        assert_eq!(pick(&rows, amt, &[v4.address], &[morpho]).unwrap().lender, aave);
        assert_eq!(pick(&rows, amt, &[v4.address], &[morpho]).unwrap().fee, U256::from(1u64));
        let e = pick(&rows, U256::from(2000u64), &[], &[]).unwrap_err();
        assert!(e.starts_with("нет кредитора") && e.contains("доступно"));
    }
}
