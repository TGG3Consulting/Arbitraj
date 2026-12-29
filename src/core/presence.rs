//! Файл: core/presence.rs
//! Что делает: есть ли монета на одной площадке и в какой роли (часть справочника, шаг 1 ТЗ):
//! у биржи — сеть BSC с адресом контракта, ввод и вывод, пара торгуется (статус, покупка и продажа через API),
//! биржа примет наш тип ордера на паре (решение 254), пришедший стакан; у DEX — допущенный пул с USDT
//! для того же адреса контракта или — если включено (решение 52) — пул с промежуточной монетой из списка.
//! Кто вызывает: core/registry.rs (build).
//! От чего зависит: core/types, market_state.rs, registry.rs (Presence, Exclusion, Inputs).
//! Настройки: нет своих (имя сети группы — venue.bsc_network или, решение 431, venue.<сеть>_network — читают rebuild.rs и
//! rebuild_build.rs).

use alloy_primitives::Address;

use crate::core::types::{CoinNetworkInfo, VenueId};

use super::intermediate::Intermediate;
use super::market_state::MarketState;
use super::registry::{Exclusion, Inputs, Presence};

/// Монета на бирже: сеть BSC и адрес контракта (адаптер ставит адрес только для сети BSC; сеть узнаётся по
/// названию bsc — venue.bsc_network), статусы ввода и вывода, состояние спот-пары (MarketEvent::SpotPairs) и стакан.
/// Причины по порядку: нет сети BSC → сеть есть, адреса нет → пары нет (или справочник пар ещё не пришёл) →
/// справочнику пар верить нельзя (fresh: устарел, порог не задан — pairs_fresh.rs) → пара не торгуется по статусу →
/// через API нельзя ни купить, ни продать → биржа не примет наш ордер на паре (решение 254, order_block) → стакан не
/// пришёл.
/// Покупка и продажа через API по отдельности закрывают свою сторону (can_buy / can_sell), а не всю монету.
/// Решение 431: `nets` — записи сети группы справочника (core/net_chain.rs, registry_chains.rs), `bsc` — имя этой сети у
/// биржи (сеть по умолчанию — venue.bsc_network; другая — venue.<сеть>_network).
/// Принимает: биржу, тикер, сети монеты, имя сети группы (None — не задано), свежесть справочника пар, рынок.
/// Ошибок нет.
pub fn cex(
    venue: &VenueId,
    ticker: &str,
    nets: &[&CoinNetworkInfo],
    bsc: Option<&str>,
    fresh: &Result<(), String>,
    market: &MarketState,
) -> Presence {
    let with_contract = nets.iter().find(|i| i.asset.contract.is_some());
    let net = with_contract.or_else(|| nets.iter().find(|i| Some(i.network.as_str()) == bsc));
    let cash = &crate::core::types::Cash::Base;
    let pair = market.pair(venue, ticker, cash);
    let excluded = match (net, with_contract, pair) {
        (None, _, _) => vec![Exclusion::NoBscNetwork],
        (Some(_), None, _) => vec![Exclusion::NoContract],
        (_, _, None) => vec![Exclusion::NoSpotBook],
        _ if fresh.is_err() => vec![Exclusion::PairsStale(
            fresh.clone().err().unwrap_or_default(),
        )],
        (_, _, Some(p)) if !p.online => vec![Exclusion::PairNotTrading(p.status)],
        (_, _, Some(p)) if !p.api_buy && !p.api_sell => vec![Exclusion::NoApiTrading],
        (_, _, Some(p)) if p.order_block.is_some() => vec![Exclusion::OrderTypeNotAccepted(
            p.order_block.clone().unwrap_or_default(),
        )],
        _ if super::ask::own_book(market, venue, ticker, cash).is_none() => vec![Exclusion::NoSpotBook],
        _ => vec![],
    };
    Presence {
        venue: venue.clone(),
        ticker: ticker.to_string(),
        network: net.map(|i| i.network.clone()),
        can_receive: net.is_some_and(|i| i.deposit_enabled),
        can_send: net.is_some_and(|i| i.withdraw_enabled),
        can_buy: pair.is_some_and(|p| p.api_buy),
        can_sell: pair.is_some_and(|p| p.api_sell),
        excluded,
        info: with_contract.map(|i| (*i).clone()),
        via: None,
        more: vec![],
        base_off: vec![],
    }
}

/// Монета на DEX: допущенный пул с USDT для этого адреса контракта; если его нет и промежуточные монеты
/// включены (решение 52) — допущенный пул с промежуточной монетой, у которой самой есть допущенный пул
/// с USDT (иначе маршрут «USDT → промежуточная → монета» не собрать). Ошибок нет.
/// Принимает: DEX, адрес монеты, показное имя монеты (решение 211 — у DEX своего тикера нет), входные данные.
pub fn dex(venue: &VenueId, token: Address, ticker: &str, inp: &Inputs) -> Presence {
    let mut via = None;
    let excluded = match inp.usdt {
        None => vec![Exclusion::NoUsdtAddress],
        Some(usdt) => match admitted(venue, token, usdt, inp) {
            Ok(()) => vec![],
            Err(direct) => match inp.intermediate.get(venue) {
                Some(Intermediate::On(list)) => {
                    let found = list.iter().find(|m| {
                        admitted(venue, token, **m, inp).is_ok()
                            && admitted(venue, **m, usdt, inp).is_ok()
                    });
                    match found {
                        Some(m) => {
                            via = Some(*m);
                            vec![]
                        }
                        None => vec![direct],
                    }
                }
                Some(Intermediate::NotConfigured(why)) => {
                    vec![direct, Exclusion::IntermediateNotConfigured(why.clone())]
                }
                _ => vec![direct],
            },
        },
    };
    let rfq = inp.market.source_sides(
        venue,
        inp.usdt,
        token,
        chrono::Utc::now().timestamp_millis(),
    );
    let (can_buy, can_sell) = if excluded.is_empty() {
        (true, true)
    } else {
        rfq.unwrap_or((true, true))
    };
    let excluded = if rfq.is_some_and(|(buy, sell)| buy || sell) {
        vec![]
    } else {
        excluded
    };
    Presence {
        venue: venue.clone(),
        ticker: ticker.to_string(),
        network: None,
        can_receive: true,
        can_send: true,
        can_buy,
        can_sell,
        excluded,
        info: None,
        via,
        more: vec![],
        base_off: vec![],
    }
}

/// Есть ли допущенный пул пары a–b. Ошибка — причина: пулы найдены, но не прочитаны (PoolsLoading), пулов нет
/// (NoUsdtPool) или все исключены.
fn admitted(venue: &VenueId, a: Address, b: Address, inp: &Inputs) -> Result<(), Exclusion> {
    let pools = inp.market.usdt_pools(venue, a, b);
    let bad: Vec<String> = pools
        .iter()
        .filter_map(|p| (inp.pool_ok)(p).err())
        .collect();
    if pools.is_empty() && inp.market.pools_loading(venue, a) {
        Err(Exclusion::PoolsLoading)
    } else if pools.is_empty() {
        Err(Exclusion::NoUsdtPool)
    } else if bad.len() == pools.len() {
        Err(Exclusion::PoolsExcluded(bad))
    } else {
        Ok(())
    }
}
