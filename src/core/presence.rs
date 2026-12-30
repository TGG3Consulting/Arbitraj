//! Файл: core/presence.rs
//! Что делает: есть ли монета на одной площадке и в какой роли (часть справочника, шаг 1 ТЗ):
//! у биржи — сеть BSC с адресом контракта, ввод и вывод, пара торгуется (статус, покупка и продажа через API),
//! биржа примет наш тип ордера на паре (решение 254), канал и пришедший стакан — по паре к каждой валюте биржи (решение 770); у DEX — допущенный пул с USDT
//! для того же адреса контракта или — если включено (решение 52) — пул с промежуточной монетой из списка.
//! Кто вызывает: core/registry.rs (build).
//! От чего зависит: core/types, market_state.rs, registry.rs (Presence, Exclusion, Inputs).
//! Настройки: нет своих (имя сети группы — venue.bsc_network или, решение 431, venue.<сеть>_network — читают rebuild.rs и
//! rebuild_build.rs).

use alloy_primitives::Address;

use crate::core::types::{Cash, CoinNetworkInfo, VenueId};

use super::intermediate::Intermediate;
use super::market_state::MarketState;
use super::quotes::Quotes;
use super::registry::{Exclusion, Inputs, PairSide, Presence};

/// Монета на бирже: сеть BSC и адрес контракта (адаптер ставит адрес только для сети BSC; сеть узнаётся по
/// названию bsc — venue.bsc_network), статусы ввода и вывода, состояние спот-пары (MarketEvent::SpotPairs) и стакан.
/// Причины по порядку: нет сети BSC → сеть есть, адреса нет → пары нет (или справочник пар ещё не пришёл) →
/// справочнику пар верить нельзя (fresh: устарел, порог не задан — pairs_fresh.rs) → пара не торгуется по статусу →
/// через API нельзя ни купить, ни продать → биржа не примет наш ордер на паре (решение 254, order_block) → паре не хватило
/// канала (решение 770) → стакан не пришёл.
/// Покупка и продажа через API по отдельности закрывают свою сторону (can_buy / can_sell), а не всю монету.
/// Решение 431: `nets` — записи сети группы справочника (core/net_chain.rs, registry_chains.rs), `bsc` — имя этой сети у
/// биржи (сеть по умолчанию — venue.bsc_network; другая — venue.<сеть>_network).
/// Решение 770: так проверяется пара к каждой валюте биржи (`quotes`); причины остальных пар — в `more`, основной — в `base_off`, если
/// годна другая.
/// Принимает: биржу, тикер, сети монеты, имя сети группы (None — не задано), свежесть справочника пар, валюты
/// биржи (None — основная не задана), рынок.
/// Ошибок нет.
pub fn cex(
    venue: &VenueId,
    ticker: &str,
    nets: &[&CoinNetworkInfo],
    bsc: Option<&str>,
    fresh: &Result<(), String>,
    quotes: Option<&Quotes>,
    market: &MarketState,
) -> Presence {
    let with_contract = nets.iter().find(|i| i.asset.contract.is_some());
    let net = with_contract.or_else(|| nets.iter().find(|i| Some(i.network.as_str()) == bsc));
    let side = |cash: &Cash| pair_side(market, (venue, ticker), cash, fresh);
    let base = side(&Cash::Base);
    let mut p = Presence {
        venue: venue.clone(),
        ticker: ticker.to_string(),
        network: net.map(|i| i.network.clone()),
        can_receive: net.is_some_and(|i| i.deposit_enabled),
        can_send: net.is_some_and(|i| i.withdraw_enabled),
        can_buy: base.can_buy,
        can_sell: base.can_sell,
        excluded: base.excluded,
        info: with_contract.map(|i| (*i).clone()),
        via: None,
        more: vec![],
        base_off: vec![],
    };
    match (net, with_contract) {
        (None, _) => p.excluded = vec![Exclusion::NoBscNetwork],
        (Some(_), None) => p.excluded = vec![Exclusion::NoContract],
        _ => {
            if let Some(q) = quotes {
                other_pairs(&mut p, q, side);
            }
        }
    }
    p
}

/// Решение 770: остальные пары монеты и причина пары к основной валюте (проект, 2.7). Монета на бирже есть, если годна хоть одна
/// пара или ею ведётся начатое. Одна валюта — ничего не меняется. Ошибок нет.
fn other_pairs(p: &mut Presence, quotes: &Quotes, side: impl Fn(&Cash) -> PairSide) {
    p.more = quotes.list.iter().filter(|(c, _)| !c.is_base()).map(|(c, _)| side(c)).collect();
    // Валюты нет в списке, но ею ещё идёт сделка или возврат: годная пара — с причиной NotInList, новых направлений не даёт.
    let mut served = false;
    for (c, t) in &quotes.held {
        let mut m = side(c);
        if m.excluded.is_empty() {
            m.excluded = vec![Exclusion::NotInList(t.clone())];
            served = true;
        }
        p.more.push(m);
    }
    let good = |f: fn(&PairSide) -> bool| p.more.iter().any(|m| m.excluded.is_empty() && f(m));
    let (buy, sell) = (good(|m| m.can_buy), good(|m| m.can_sell));
    let dropped = !quotes.list.iter().any(|(c, _)| c.is_base());
    if p.excluded.is_empty() && dropped {
        p.base_off = vec![Exclusion::NotInList(quotes.main.clone())];
    } else if !p.excluded.is_empty() && (buy || sell || served) {
        p.base_off = std::mem::take(&mut p.excluded);
    }
    if !p.base_off.is_empty() {
        (p.can_buy, p.can_sell) = (buy, sell);
    }
}

/// Одна пара монеты на бирже: торгуется ли, через API, наш ли тип ордера, есть ли канал и стакан. Причина — первая из порядка cex.
/// Ошибок нет.
fn pair_side(market: &MarketState, (venue, ticker): (&VenueId, &str), cash: &Cash, fresh: &Result<(), String>) -> PairSide {
    let pair = market.pair(venue, ticker, cash);
    let excluded = match (pair, fresh) {
        (None, _) => vec![Exclusion::NoSpotBook],
        (_, Err(why)) => vec![Exclusion::PairsStale(why.clone())],
        (Some(p), _) if !p.online => vec![Exclusion::PairNotTrading(p.status)],
        (Some(p), _) if !p.api_buy && !p.api_sell => vec![Exclusion::NoApiTrading],
        (Some(p), _) if p.order_block.is_some() => vec![Exclusion::OrderTypeNotAccepted(p.order_block.clone().unwrap_or_default())],
        _ => match market.no_channel(venue, ticker, cash) {
            Some(why) => vec![Exclusion::NoChannel(why.to_string())],
            None if super::ask::own_book(market, venue, ticker, cash).is_none() => vec![Exclusion::NoSpotBook],
            None => vec![],
        },
    };
    PairSide {
        cash: cash.clone(),
        can_buy: pair.is_some_and(|p| p.api_buy),
        can_sell: pair.is_some_and(|p| p.api_sell),
        excluded,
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
