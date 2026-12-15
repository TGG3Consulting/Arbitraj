//! Файл: core/settlement_network.rs.
//! Что делает: сверяет расчётный ERC-20 площадки DEX с записью справочника сетей биржи (одна запись на сеть и адрес,
//! не нативная монета). Сверки шагов денежного круга до отправки (Market::guard, token_network) удалены вместе с кругом
//! (решение 516, шаг 4, часть 2).
//! Кто вызывает: settlement_market.rs (Market::new), settlement_pool.rs, net_ready.rs.
//! От чего зависит: native.rs, типы ядра.
//! Настройки: нет.
use super::{
    engine::Core,
    types::{Asset, CoinNetworkInfo},
};

/// Физический адрес и выбранное биржей имя сети должны определять одну валюту этого счёта.
pub(super) fn unique<'a>(
    rows: &'a [CoinNetworkInfo],
    venue: &super::types::VenueId,
    network: &str,
    token: &Asset,
) -> Result<&'a CoinNetworkInfo, String> {
    let mut matching = rows.iter().filter(|r| {
        r.venue == *venue && r.network == network && r.asset == *token && token.contract.is_some()
    });
    let first = matching
        .next()
        .ok_or("Биржа не подтвердила сеть и контракт расчётного токена")?;
    if matching.next().is_some() || first.asset.ticker.trim().is_empty() {
        return Err("Контракт и сеть не определяют единственный биржевой тикер".into());
    }
    Ok(first)
}

/// Адрес, которым ядро связывает нативную монету с обёрткой для поиска пулов, не доказывает
/// возможность ввода и вывода ERC-20 на бирже.
pub(super) fn erc20<'a>(
    core: &Core,
    rows: &'a [CoinNetworkInfo],
    venue: &super::types::VenueId,
    network: &str,
    token: &Asset,
) -> Result<&'a CoinNetworkInfo, String> {
    let row = unique(rows, venue, network, token)?;
    if super::native::is_native(core, &row.asset) {
        return Err(
            "Биржа сообщила нативную монету сети, для расчёта требуется переводимый ERC-20".into(),
        );
    }
    Ok(row)
}
