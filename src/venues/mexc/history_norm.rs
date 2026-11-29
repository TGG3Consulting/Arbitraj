//! Файл: venues/mexc/history_norm.rs
//! Что делает: приводит записи истории вывода и депозита MEXC к виду заявки ядра — наружу сеть кодом справочника
//! (netWork, как CoinNetworkInfo.network и сеть заявки) и тикер монеты заявки. Без этого записи MEXC расходились с
//! заявкой для всех сетей:
//! - история депозитов отдаёт в поле network отображаемое имя сети (запись OWL 2026-11: «BNB Smart Chain(BEP20)» при
//!   коде «BSC», venues/mexc/history_coin_tests.rs), а coin — сетевое имя монеты («USDT-BSC» при запросе coin=USDT);
//! - история вывода может прийти без network («MEXC документирует отсутствие network в истории мультисетевого актива»,
//!   history_coin.rs withdrawal_fee).
//!
//! Правила (ничего не угадывается): сеть заявки подставляется только записи вывода, найденной по ID заявки
//! (venue_ref = ID заявки); отображаемое имя меняется на код, только если ему соответствует ровно один код этой
//! монеты в config/getall; сетевое имя монеты — на тикер заявки, если справочник сети подтверждает тот же актив
//! (history_coin.rs hold_ticker) или имя ровно «<тикер заявки>-<код сети записи>» без учёта регистра (решение арбитра
//! 29.11.2026 по двум живым записям: «USDT-BSC» — OWL, «USDC-BASE» — MOEW). Других форм не угадываем.
//! Кто вызывает: mod.rs (deposit_status, withdrawal_status_for).
//! От чего зависит: history_coin.rs, networks_parse.rs (names: (монета, код) → отображаемое имя), core/types.
//! Настройки: нет.
//!
//! Официальная документация: «Query the currency information» GET /api/v3/capital/config/getall
//! https://www.mexc.com/api-docs/spot-v3/wallet-endpoints/query-the-currency-information — networkList: network
//! («Withdraw network display name (legacy parameter, will be deprecated)»), netWork («Withdraw network (new
//! parameter)»); «Deposit History(supporting network)» GET /api/v3/capital/deposit/hisrec — coin, network.

use std::collections::HashMap;

use crate::core::types::{Asset, Transfer};

use super::history_coin::HistoryCoins;

/// (монета, код netWork) → отображаемое имя network (networks_parse.rs Parsed.names).
pub(super) type Names = HashMap<(String, String), String>;

/// Что делает: код сети монеты по отображаемому имени. Принимает: справочник имён, тикер, имя.
/// Возвращает: код; None — имя не известно или ему соответствует не один код. Ошибок нет.
pub(super) fn code_of(names: &Names, ticker: &str, display: &str) -> Option<String> {
    let mut codes = names
        .iter()
        .filter(|((t, _), d)| t == ticker && d.as_str() == display)
        .map(|((_, c), _)| c.clone());
    let first = codes.next()?;
    codes.next().is_none().then_some(first)
}

/// Что делает: тикер монеты записи → тикер заявки, если (1) справочник сети подтверждает тот же актив
/// (history_coin.rs hold_ticker) или (2) имя монеты — «<тикер заявки>-<код сети записи>» без учёта регистра (живые
/// записи MEXC: «USDT-BSC» при сети BSC — OWL; «USDC-BASE» при netWork «BASE» — MOEW 29.11.2026). Других форм не
/// угадываем. Принимает: справочник истории, сеть записи (имя или код, для справочника), код сети записи, тикер заявки,
/// запись. Ошибок нет.
fn ticker(
    history: Option<&HistoryCoins>,
    (network, code): (&str, &str),
    wanted: &str,
    t: &mut Transfer,
) {
    if t.asset.ticker == wanted {
        return;
    }
    let listed = history.and_then(|h| h.hold_ticker(network, &t.asset.ticker)) == Some(wanted);
    let suffixed = !code.is_empty()
        && t.asset
            .ticker
            .eq_ignore_ascii_case(&format!("{wanted}-{code}"));
    if listed || suffixed {
        t.asset.ticker = wanted.to_owned();
    }
}

/// Что делает: запись вывода, полученная по ID заявки `created`, — к виду заявки (шапка). Комиссию в валюте записи
/// вызывающий разбирает до этого (history_coin.rs withdrawal_fee — по сырым полям). Принимает: имена, историю, заявку
/// (принятый вывод), запись. Ошибок нет: запись не того ID — без изменений.
pub(super) fn withdrawal(
    names: &Names,
    history: Option<&HistoryCoins>,
    created: &Transfer,
    sent: &mut Transfer,
) {
    if created.venue_ref.is_empty() || sent.venue_ref != created.venue_ref {
        return;
    }
    let raw = sent.network.clone();
    if raw.is_empty() {
        sent.network = created.network.clone();
    } else if let Some(code) = code_of(names, &created.asset.ticker, &raw) {
        sent.network = code;
    }
    let net = if raw.is_empty() {
        created.network.clone()
    } else {
        raw
    };
    let code = sent.network.clone();
    ticker(history, (&net, &code), &created.asset.ticker, sent);
}

/// Что делает: запись депозита, найденная по хешу транзакции, — к виду заявки: тикер монеты запроса (asset; запрос
/// deposit/hisrec идёт по coin = этот тикер) и сеть кодом. Сеть заявки не подставляется (в запросе статуса депозита её
/// нет). Принимает: имена, историю, монету запроса, запись. Ошибок нет.
pub(super) fn deposit(
    names: &Names,
    history: Option<&HistoryCoins>,
    asset: &Asset,
    t: &mut Transfer,
) {
    let raw = t.network.clone();
    if let Some(code) = code_of(names, &asset.ticker, &raw) {
        t.network = code;
    }
    let code = t.network.clone();
    ticker(history, (&raw, &code), &asset.ticker, t);
}

#[cfg(test)]
#[path = "history_norm_tests.rs"]
mod tests;
