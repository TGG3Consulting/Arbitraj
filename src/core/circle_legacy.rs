//! Файл: core/circle_legacy.rs.
//! Что делает: старые записи денежного круга (USDC ↔ USDT) после его удаления (решение 516, шаг 4, часть 2). Исполнения
//! круга в коде больше нет; сделки с поручением в плане (ключ `settlement_cycle`), позиции остатка круга и записи
//! core_state видов settlement_action / settlement_path / settlement_manual_part остаются в базе как есть (решение по
//! данным — за владельцем) и только читаются: бронь денег открытой сделки круга (ledger.rs, cash_holds.rs, cash_return_hold.rs,
//! storage/cex_funds_watch.rs) держится, монета такой сделки занята (coin_ride.rs), возврата выручки у неё нет
//! (cash_return_deal.rs), при запуске она не прерывается и не возобновляется — строка журнала (ledger_load.rs).
//! Кто вызывает: ledger.rs, ledger_load.rs, persist.rs, cash_holds.rs, cash_return_hold.rs, cash_return_deal.rs,
//! coin_ride.rs, withdraw_recovery.rs.
//! От чего зависит: deal.rs, coin_key.rs, engine.rs.
//! Настройки: нет.

use super::{
    coin_key::CoinKey,
    deal::Deal,
    engine::{Core, lk},
};

/// Ключ плана сделки круга: поручение (раньше settlement_cycle::FIELD).
pub const FIELD: &str = "settlement_cycle";
/// Ключ плана позиции из круга BingX: попытка, код и подписант (раньше settlement_cycle_gate::RECOVERY, решение 515).
pub(super) const RECOVERY: &str = "funding_recovery";
/// Ключ плана сделки круга: id выделенной позиции остатка (раньше settlement_rest::CHILD).
const CHILD: &str = "settlement_rest";

/// Что делает: есть ли у сделки поручение денежного круга (старая запись). Принимает: сделку. Ошибок нет.
pub fn is_cycle(d: &Deal) -> bool {
    d.plan.get(FIELD).is_some()
}

/// Что делает: монета занята открытой старой сделкой круга — новых сделок и ручных действий по ней нет, пока решение
/// по записи не принято. Принимает: ядро, ключ монеты. Ошибок нет.
pub(super) fn pending(core: &Core, key: &CoinKey) -> bool {
    lk(&core.inner.deals)
        .values()
        .any(|d| d.is_open() && is_cycle(d) && CoinKey::of(&d.direction.asset) == *key)
}

/// Что делает: карточку закрытия старой сделки круга, вся монета которой ушла в позицию остатка, даёт позиция
/// (решение 505). Принимает: сделку. Ошибок нет.
pub(super) fn card_in_child(deal: &Deal) -> bool {
    deal.plan.get(CHILD).is_some() && deal.proceeds.is_zero()
}

/// Текст строки журнала об открытой старой сделке круга при запуске.
pub(super) fn open_note(d: &Deal) -> String {
    format!(
        "{}: открытая сделка денежного круга (шаг {:?}) — круг удалён (решение 516), сделка не ведётся и не \
         прерывается; бронь денег держится; решение по записи — за владельцем",
        d.id, d.step
    )
}
