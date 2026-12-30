//! Файл: gateway/quote_stage.rs
//! Что делает: признак «финальная котировка расчёта» (решение 95) — общий для ядра и адаптеров. Ядро ищет объём
//! кандидата дешёвыми котировками (математика площадки), а найденный оптимум пересчитывает ещё раз внутри
//! `final_scope`: так адаптер узнаёт, что это котировка, по которой решается «торговать или нет», и может отдать
//! цену того, кто реально исполнит обмен (у DEX — агрегатор KyberSwap при exec.via_kyber). Ядро о площадках не знает:
//! оно только ставит признак; что с ним делать — решает адаптер. Признак задаётся на задачу tokio (task_local), как
//! класс срочности (urgency.rs); новая задача его не наследует.
//! Решение 121 B5: `final_external` — финальная котировка площадки идёт к внешнему исполнителю с лимитом запросов
//! (KyberSwap при exec.via_kyber = да). Ядро по нему решает, применять ли фильтр kyber.final_gate_usd, не зная
//! площадок и не импортируя адаптеры: имя переключателя живёт здесь, в шлюзе.
//! Кто вызывает: core/profit.rs (ставит признак, спрашивает final_external), venues/bsc_dex/venue.rs (читает в quote).
//! От чего зависит: tokio (task_local), settings/read.rs.
//! Настройки: exec.via_kyber [площадка DEX] — только чтение в final_external.
//! Решение 539 (шаг 4, часть 3 удаления денежного круга): признак денежного шага (settlement / settlement_if,
//! settlement_quote_supported) удалён — его никто не ставил после части 2 (решение 529).

use std::future::Future;

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::settings::store::Store;

tokio::task_local! {
    static CALC_DEADLINE: tokio::time::Instant;
    static FINAL: bool;
    static MEMORY_ONLY: bool;
    static BUY_BUDGET: Option<(VenueId, alloy_primitives::Address, rust_decimal::Decimal)>;

}

/// Общий срок расчёта кандидата, включая обе ноги.
pub async fn with_calc_deadline<F: Future>(
    deadline: Option<tokio::time::Instant>,
    work: F,
) -> F::Output {
    match deadline {
        Some(end) => CALC_DEADLINE.scope(end, work).await,
        None => work.await,
    }
}

pub fn calc_deadline() -> Option<tokio::time::Instant> {
    CALC_DEADLINE.try_with(|end| *end).ok()
}

/// Выполняет работу как финальную котировку расчёта. Принимает: работу. Возвращает: её результат. Ошибок нет.
pub async fn final_scope<F: Future>(work: F) -> F::Output {
    FINAL.scope(true, work).await
}

/// Как `final_scope`, но только если `on` (решение 129: перенос признака в поток счёта котировки DEX,
/// venues/bsc_dex/quote/cpu.rs). Ошибок нет.
pub async fn final_if<F: Future>(on: bool, work: F) -> F::Output {
    if on {
        FINAL.scope(true, work).await
    } else {
        work.await
    }
}

/// Principal in the specific cash token available for this final purchase. An
/// unrelated venue or another token cannot interpret the number as its budget.
pub async fn with_buy_budget<F: Future>(
    venue: &VenueId,
    cash: Option<alloy_primitives::Address>,
    amount: rust_decimal::Decimal,
    work: F,
) -> F::Output {
    BUY_BUDGET
        .scope(cash.map(|token| (venue.clone(), token, amount)), work)
        .await
}
pub fn buy_budget(venue: &str, cash: alloy_primitives::Address) -> Option<rust_decimal::Decimal> {
    BUY_BUDGET
        .try_with(|scope| {
            scope
                .as_ref()
                .and_then(|(v, t, n)| (v.0 == venue && *t == cash).then_some(*n))
        })
        .ok()
        .flatten()
}
/// Идёт ли сейчас финальная котировка расчёта. Не задано — нет. Ошибок нет.
pub fn is_final() -> bool {
    FINAL.try_with(|f| *f).unwrap_or(false)
}

/// Решение 770: снимок котировки, взятый внутри работы, узел не ждёт ни за чем: чего нет в памяти адаптера, считается по худшему случаю (разрешение кошелька — его
/// газ нужен) и дочитывается фоном в общую память. Так считается обмен валюты возврата (core/cash_route_cost.rs). Ошибок нет.
pub async fn memory_only<F: Future>(work: F) -> F::Output {
    MEMORY_ONLY.scope(true, work).await
}

/// Просит ли вызывающий снимок без ожидания узла (memory_only). Не задано — нет. Ошибок нет.
pub fn is_memory_only() -> bool {
    MEMORY_ONLY.try_with(|on| *on).unwrap_or(false)
}

/// Применимость собственного лимита финальных запросов KyberSwap.
pub fn kyber_final(settings: &Store, venue: &VenueId) -> bool {
    settings
        .flag(
            "exec.via_kyber",
            At {
                venue: Some(&venue.0),
                coin: None,
            },
        )
        .unwrap_or(false)
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use alloy_primitives::Address;
    use rust_decimal::Decimal;
    #[tokio::test]
    async fn principal_is_scoped_to_the_buying_venue_and_physical_cash() {
        let venue = VenueId("eth_dex".into());
        let token = Address::repeat_byte(1);
        let budget = Decimal::from(2);
        with_buy_budget(&venue, Some(token), budget, async {
            assert_eq!(buy_budget("eth_dex", token), Some(budget));
            assert!(buy_budget("base_dex", token).is_none());
            assert!(buy_budget("eth_dex", Address::repeat_byte(2)).is_none());
            with_buy_budget(&venue, None, budget, async {
                assert!(buy_budget("eth_dex", token).is_none());
            })
            .await;
        })
        .await;
        assert!(buy_budget("eth_dex", token).is_none());
    }
}
