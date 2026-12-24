//! Файл: core/cash_return_state/restart/claim.rs
//! Что делает: решение 624 — приход, который бот успел привязать к возврату до перезапуска (таблица deposit_log_claim файла
//! учёта, её пишет площадка DEX — venues/bsc_dex/wallet/deposit_log.rs): деньги дошли, спрашивать никого не нужно.
//! Кто вызывает: restart.rs. От чего зависит: storage (файл учёта). Настройки: нет.

use rust_decimal::Decimal;

use crate::core::engine::Core;

use super::super::search::Lost;

/// Сколько зачислено по записи привязки этого перевода; None — записи нет, их несколько или сумма не сходится с выводом
/// (тогда выясняется обычным поиском). Ошибок нет.
pub(super) async fn credited(core: &Core, x: &Lost) -> Option<Decimal> {
    let (relay, from) = (x.relay.clone(), x.from.0.clone());
    let read = core.inner.deps.db.ledger().read(move |c| {
        let mut q = c.prepare("SELECT raw_amount FROM deposit_log_claim WHERE deal=?1 AND sender=?2")?;
        let rows = q.query_map([relay, from], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()
    });
    match read.await.ok()?.as_slice() {
        [raw] => amount(raw, x.qty),
        _ => None,
    }
}

/// Сумма в монете по записанному числу единиц токена. Знаков токена в записи нет: берётся та степень десяти, при которой
/// пришло не больше выведенного и больше половины (такая одна). Принимает: единицы, сумму вывода. Ошибок нет.
pub(super) fn amount(raw: &str, sent: Decimal) -> Option<Decimal> {
    let units = raw.parse::<i128>().ok().filter(|n| *n > 0)?;
    (0..=Decimal::MAX_SCALE)
        .filter_map(|scale| Decimal::try_from_i128_with_scale(units, scale).ok())
        .find(|v| *v <= sent && *v * Decimal::TWO > sent)
        .map(|v| v.normalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_become_amount_by_the_sum_sent() {
        let d = |s: &str| s.parse::<Decimal>().unwrap();
        for (raw, sent, want) in [
            ("44070000", "45.07", Some("44.07")),
            ("44070000000000000000", "45.07", Some("44.07")),
            ("45070000", "45.07", Some("45.07")),
            ("4600000", "45.07", None),
            ("0", "45.07", None),
            ("мусор", "45.07", None),
        ] {
            assert_eq!(amount(raw, d(sent)), want.map(d), "{raw}");
        }
    }
}
