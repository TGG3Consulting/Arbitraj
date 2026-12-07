//! Файл: venues/record_view.rs
//! Что делает: общее правило адаптеров бирж для подтверждённой записи вывода и депозита (аудит круга Base 29.11.2026,
//! правило арбитра): запись, привязанная к ID заявки (или к хешу), отдаётся ядру в виде заявки — тикер и сеть заявки
//! (сеть — код сети ядра для этой биржи, как в CoinNetworkInfo.network); пустую сеть "" наружу не отдавать, если сеть
//! известна из заявки. Сырые значения записи, если отличаются, — строкой для журнала (пишет адаптер своим ctx.log).
//! Ядро сверяет сеть и тикер строго (core/settlement_transfer.rs verified) — запись биржи с другим написанием сети
//! («baseusdc», «BASE», "") рвала сверку после того, как деньги уже ушли.
//! Кто вызывает: адаптеры бирж (withdrawal_status_for, deposit_status) — htx, bitget, bingx, binance, poloniex, xt,
//! gate, kucoin.
//! От чего зависит: core/types (Transfer, Asset).
//! Настройки: нет.

use crate::core::types::{Asset, Transfer};

/// Что делает: запись вывода, найденная по ID заявки (created.venue_ref), — в виде заявки: сеть заявки (пустая или иная
/// сеть записи заменяется), тикер заявки, если тикер записи тот же без учёта регистра (иной тикер не трогается — ядро
/// назовёт несовпадение). Сеть/контракт актива (asset.chain, asset.contract) не подставляются: их привязывает адаптер
/// только по своим фактам (например, Binance bind_net_withdrawal). Запись с другим ID не трогается.
/// Принимает: принятую заявку (Transfer из withdraw / pending::created), найденную запись. Возвращает: (перевод, строка
/// для журнала — сырые сеть/тикер записи, если отличались). Ошибок нет.
pub fn withdrawal_as_request(
    created: &Transfer,
    mut found: Transfer,
) -> (Transfer, Option<String>) {
    if found.venue_ref != created.venue_ref {
        return (found, None);
    }
    let mut raw = vec![];
    if !created.network.is_empty() && found.network != created.network {
        raw.push(format!("сеть «{}» → «{}»", found.network, created.network));
        found.network = created.network.clone();
    }
    if found
        .asset
        .ticker
        .eq_ignore_ascii_case(&created.asset.ticker)
    {
        if found.asset.ticker != created.asset.ticker {
            raw.push(format!(
                "тикер «{}» → «{}»",
                found.asset.ticker, created.asset.ticker
            ));
        }
        found.asset.ticker = created.asset.ticker.clone();
    }
    let note = (!raw.is_empty()).then(|| {
        format!(
            "{}: запись вывода {} в виде заявки: {}",
            found.venue.0,
            found.venue_ref,
            raw.join(", ")
        )
    });
    (found, note)
}

/// Что делает: запись депозита, найденная по хешу запроса, — тикер запроса (только строка тикера), если тикер записи тот же без учёта
/// регистра; пустая сеть записи заменяется known (код сети ядра, если адаптер знает его без записи — например, монета
/// в справочнике имеет одну сеть с этим именем), иначе остаётся. Принимает: монету запроса, запись, известную сеть.
/// Возвращает: (перевод, строка для журнала или None). Ошибок нет.
pub fn deposit_as_asked(
    asset: &Asset,
    mut found: Transfer,
    known: Option<&str>,
) -> (Transfer, Option<String>) {
    let mut raw = vec![];
    if let Some(net) = known.filter(|n| !n.is_empty())
        && found.network != net
    {
        raw.push(format!("сеть «{}» → «{net}»", found.network));
        found.network = net.to_string();
    }
    if found.asset.ticker.eq_ignore_ascii_case(&asset.ticker) {
        if found.asset.ticker != asset.ticker {
            raw.push(format!(
                "тикер «{}» → «{}»",
                found.asset.ticker, asset.ticker
            ));
        }
        found.asset.ticker = asset.ticker.clone();
    }
    let note = (!raw.is_empty()).then(|| {
        format!(
            "{}: запись депозита {} в виде запроса: {}",
            found.venue.0,
            found.venue_ref,
            raw.join(", ")
        )
    });
    (found, note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{TransferStatus, VenueId};
    use rust_decimal::Decimal;

    fn t(venue_ref: &str, ticker: &str, network: &str) -> Transfer {
        Transfer {
            venue: VenueId("xt".into()),
            asset: Asset {
                chain: None,
                ticker: ticker.into(),
                contract: None,
            },
            network: network.into(),
            amount: Decimal::ONE,
            status: TransferStatus::Sent,
            venue_ref: venue_ref.into(),
            tx_hash: Some("0xab".into()),
            fee: None,
            updated_at: chrono::Utc::now(),
        }
    }

    /// Вывод по ID заявки: сеть "" и регистр тикера — как в заявке; чужой ID и иной тикер не трогаются.
    #[test]
    fn withdrawal_takes_request_network_and_ticker() {
        let created = t("42", "USDC", "BASE");
        let (v, note) = withdrawal_as_request(&created, t("42", "usdc", ""));
        assert_eq!(
            (v.network.as_str(), v.asset.ticker.as_str()),
            ("BASE", "USDC")
        );
        assert!(note.unwrap().contains("сеть «» → «BASE»"));
        let (v, note) = withdrawal_as_request(&created, t("42", "USDC", "BASE"));
        assert_eq!(v.network, "BASE");
        assert!(note.is_none());
        let (v, _) = withdrawal_as_request(&created, t("43", "usdc", ""));
        assert_eq!(v.network, "");
        let (v, _) = withdrawal_as_request(&created, t("42", "MOEW", "BASE"));
        assert_eq!(v.asset.ticker, "MOEW");
    }

    /// Депозит по хешу: известная сеть заменяет пустую, тикер — запроса; без известной сети сеть записи остаётся.
    #[test]
    fn deposit_takes_known_network() {
        let asked = Asset {
            chain: None,
            ticker: "USDC".into(),
            contract: None,
        };
        let (v, note) = deposit_as_asked(&asked, t("0xab", "usdc", ""), Some("BASE"));
        assert_eq!(
            (v.network.as_str(), v.asset.ticker.as_str()),
            ("BASE", "USDC")
        );
        assert!(note.is_some());
        let (v, _) = deposit_as_asked(&asked, t("0xab", "USDC", "BSC"), None);
        assert_eq!(v.network, "BSC");
    }
}
