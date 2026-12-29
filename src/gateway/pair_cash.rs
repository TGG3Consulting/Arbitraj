//! Файл: gateway/pair_cash.rs
//! Что делает: решение 770 (критик П0.3, О2) — отказ адаптера биржи на пару в валюте, которую он не держит. Адаптер ищет пару по
//! тикеру монеты и без этой проверки ответил бы за пару к основной валюте: цена X/USDT под видом X/USDC, ордер — в чужую пару.
//! Проверка — первой строкой у котировок, снимков, ордеров, подписки, коридоров, записи окна и методов надзора стакана.
//! Поиск уже отправленного ордера (resolve_trade, inspect_settlement_order) её не проходит: он идёт по ID и символу из записи.
//! Кто вызывает: адаптеры бирж, которые держат одну валюту (venues/*/mod.rs); CoinEx — навсегда (из решения 770 исключена);
//! one_cash — core/quotes.rs.
//! Сторож полноты и проверка каждой биржи — tests/multicur_adapters_770.rs.
//! От чего зависит: core/types (Cash, Pair), gateway/errors.rs. Настройки: нет.

use crate::core::types::{Cash, Pair, VenueId};

use super::errors::{ErrorCode, GatewayError, GatewayResult};

/// Биржи, чей адаптер держит только пары к основной валюте: CoinEx из решения 770 исключена.
const ONE_CASH: [&str; 1] = ["coinex"];

/// Держит ли адаптер биржи только пары к основной валюте — ядро вторую пару ей не даёт (core/quotes.rs). Ошибок нет.
pub fn one_cash(venue: &str) -> bool {
    ONE_CASH.contains(&venue)
}

/// Что делает: адаптер держит только пары к основной валюте. Принимает: id площадки, валюту пары. Ошибки: NotApplicable —
/// другая валюта. Только сравнение в памяти.
pub fn only_base(venue: &str, cash: &Cash) -> GatewayResult<()> {
    if cash.is_base() { Ok(()) } else { Err(refused(venue, cash)) }
}

/// То же для списка подписки: чужая валюта хоть у одной пары — отказ всей подписке. Ошибки: как у only_base.
pub fn only_base_all(venue: &str, pairs: &[Pair]) -> GatewayResult<()> {
    pairs.iter().try_for_each(|p| only_base(venue, p.cash()))
}

/// Отказ: какая биржа и какая валюта. Ошибок нет.
pub fn refused(venue: &str, cash: &Cash) -> GatewayError {
    let name = match cash {
        Cash::Base => "основной валюте",
        Cash::Named(t) => t,
        Cash::Token(x) => &x.0,
    };
    let m = format!("{venue}: пар к {name} адаптер биржи не держит — за другую пару не отвечает (решение 770)");
    GatewayError::new(ErrorCode::NotApplicable, Some(VenueId(venue.into())), m)
}
