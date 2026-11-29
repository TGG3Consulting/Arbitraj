//! Файл: core/rebuild_pin.rs
//! Что делает: аудит ядра Base/Ethereum (28.11.2026) — у площадки DEX сети задан расчётный токен
//! (dex.settlement_contract), но settlement_pool::pinned его не подтвердил: адреса котируемой монеты для поиска пулов
//! нет, и presence.rs ставит монете Exclusion::NoUsdtAddress «не известен адрес USDT в BSC» — причина терялась. Здесь
//! такое исключение у площадок DEX заменяется на Exclusion::NoSettlementToken с причиной pinned.
//! Кто вызывает: core/rebuild_build.rs (после build_part группы сети).
//! От чего зависит: core/registry.rs (CoinEntry, Exclusion).
//! Настройки: нет (причина — из dex.settlement_contract через settlement_pool.rs).

use super::registry::{CoinEntry, Exclusion};

/// Что делает: заменяет NoUsdtAddress на NoSettlementToken(why) во всех присутствиях части справочника.
/// Принимает: часть справочника группы сети, причину pinned. Ошибок нет.
pub(super) fn mark(part: &mut [CoinEntry], why: &str) {
    for c in part {
        for p in &mut c.presence {
            for e in &mut p.excluded {
                if *e == Exclusion::NoUsdtAddress {
                    *e = Exclusion::NoSettlementToken(why.to_string());
                }
            }
        }
    }
}
