//! Файл: core/subscribe_pairs.rs
//! Что делает: решение 770 (проект, 9.1) — пары подписки площадки и их порядок; по порядку адаптер режет лишнее, если каналов не
//! хватает, и прогревает ставки. У биржи со списком валют:
//! 1) пары обмена и K — между деньгами биржи (quotes.rs loaded), в обе стороны: какая из них есть на бирже, знает её справочник;
//! 2) пары идущих сделок и незаконченных возвратов — в любой валюте, и в убранной из списка;
//! 3) пары к основной валюте — прежний список и порядок (subscribe.rs);
//! 4) пары монет к остальным валютам: сначала монеты без пары к основной, затем вторые пары.
//!
//! Списка нет и ни одна сделка или возврат в другой валюте не идёт — только п. 3, как раньше. CoinEx держит одну валюту — тоже только он.
//! DEX — монеты, которые торгуются в основной валюте хоть одной биржи, первыми; монеты ради второй валюты — после них.
//! Кто вызывает: core/subscribe.rs, core/feed_hold.rs. От чего зависит: quotes.rs, feed_hold.rs, registry.rs, market_read.rs, venue_ticker.rs.
//! Настройки: через quotes.rs — venue.quote_asset, venue.quote_list.

use std::collections::HashSet;

use crate::core::types::{Asset, Cash, Pair, VenueId};
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::engine::{Core, lk, rd};

/// Пары подписки площадки и набор валют для адаптера (кроме основной: её адаптер знает сам). Одна валюта — набор пуст.
pub type Want = (Vec<Pair>, Vec<String>);

/// Пары списка монет к основной валюте. Ошибок нет.
pub(super) fn base(list: Vec<Asset>) -> Vec<Pair> {
    list.into_iter().map(|a| Pair::new(a, Cash::Base)).collect()
}

/// Подписка биржи. Принимает: ядро, биржу, прежний список монет. Возвращает: пары в порядке шапки и набор валют. Ошибок нет.
pub(super) fn cex(core: &Core, venue: &VenueId, list: Vec<Asset>) -> Want {
    let main = base(list);
    let loaded = super::quotes::loaded(core, venue);
    if loaded.is_empty() {
        return (main, loaded);
    }
    let mut first = swaps(core, venue, &loaded);
    let deals = deals(core, venue);
    // Монет этой биржи в справочнике ещё нет (запуск: её сети не пришли) и сделок нет — подписка только ради пары обмена была бы лишней: через
    // миг её сменит полная (критик П3.2, М4; сети другой биржи могли прийти раньше — критик О4/О5, М1).
    let known = |c: &super::registry::CoinEntry| c.presence.iter().any(|p| &p.venue == venue && p.info.is_some());
    if deals.is_empty() && !rd(&core.inner.coins).iter().any(known) {
        return (main, loaded);
    }
    first.extend(deals);
    (join(first, main, others(core, venue)), loaded)
}

/// Подписка выключенной биржи, у которой ещё идут сделки или возвраты: `had` — что подписано сейчас. Ошибок нет.
pub(super) fn held(core: &Core, venue: &VenueId, had: &[Pair]) -> Want {
    let loaded = super::quotes::loaded(core, venue);
    let mut first = swaps(core, venue, &loaded);
    first.extend(deals(core, venue));
    let known = |p: &&Pair| matches!(p.cash(), Cash::Named(t) if loaded.iter().any(|q| **q == **t)) || p.cash().is_base();
    (join(first, had.iter().filter(known).cloned().collect(), vec![]), loaded)
}

/// Пары между деньгами биржи: основная валюта и набор. Ошибок нет.
fn swaps(core: &Core, venue: &VenueId, loaded: &[String]) -> Vec<Pair> {
    let at = At { venue: Some(&venue.0), coin: None };
    let Ok(main) = venue_quotes::base(&core.inner.deps.settings, at) else { return vec![] };
    let all: Vec<&String> = std::iter::once(&main).chain(loaded).collect();
    let coin = |t: &str| Asset { chain: None, ticker: t.into(), contract: None };
    let to = |cash: &str| {
        let others = all.iter().filter(move |t| **t != cash);
        others.map(|t| Pair::new(coin(t), venue_quotes::label(&main, cash))).collect::<Vec<_>>()
    };
    all.iter().flat_map(|q| to(q.as_str())).collect()
}

/// Пары идущих сделок и незаконченных возвратов на бирже, тикер — её. Ошибок нет.
fn deals(core: &Core, venue: &VenueId) -> Vec<Pair> {
    let all = super::feed_hold::pairs(core, venue);
    all.into_iter().map(|(a, cash)| Pair::new(super::venue_ticker::on_venue(core, &a, venue), cash)).collect()
}

/// Пары монет биржи к остальным валютам её списка: монеты без пары к основной — первыми, дальше по тикеру. Валюта не из списка держится
/// только парами своих сделок (deals). Ошибок нет.
fn others(core: &Core, venue: &VenueId) -> Vec<Pair> {
    let Some(quotes) = super::quotes::Quotes::of(core, venue) else { return vec![] };
    let mut out: Vec<(bool, Pair)> = vec![];
    let coins = rd(&core.inner.coins);
    let market = crate::market_rd!(core.inner.market);
    for c in coins.iter() {
        for p in c.presence.iter().filter(|p| &p.venue == venue && p.info.is_some()) {
            let has_main = market.pair(venue, &p.ticker, &Cash::Base).is_some();
            let a = Asset { chain: c.asset.chain.clone(), ticker: p.ticker.clone(), contract: c.asset.contract };
            // Справочник бывает ещё по прежнему списку: валюты — по нынешнему.
            let sides = p.more.iter().filter(|m| quotes.list.iter().any(|(c, _)| *c == m.cash));
            out.extend(sides.map(|m| (has_main, Pair::new(a.clone(), m.cash.clone()))));
        }
    }
    drop((market, coins));
    out.sort_by(|a, b| (a.0, &a.1.ticker).cmp(&(b.0, &b.1.ticker)));
    out.into_iter().map(|(_, p)| p).collect()
}

/// Набор прежний, порядок мест новый (сделка началась, узнали пары монет) — отдать его адаптеру без новой подписки (критик П3.2, О4). У
/// биржи с одной валютой — ничего. Ошибок нет.
pub(super) fn reorder(core: &Core, venue: &VenueId, (pairs, loaded): Want) {
    if !loaded.is_empty()
        && lk(&core.inner.subs).moved(venue, &pairs)
        && let Some(v) = core.inner.deps.gw.now(venue)
    {
        v.reorder(pairs);
    }
}

/// Место в каналах занято не той парой — биржа подписывается заново, раз на приход справочника пар (критик П3.2, М5). Ошибок нет.
pub(super) fn reseat(core: &Core, venue: &VenueId, want: &Want) {
    if let Some(at) = wrong_seats(core, venue, want) {
        lk(&core.inner.subs).reseat(venue, at);
    }
}

/// Вторая пара монеты стакан держит, а пара старшего места (обмен, сделка, основная валюта, монета без пары к основной) осталась без канала:
/// биржу подписали, пока её пары ещё не были известны. Возвращает: время справочника пар, по которому это видно. None — места верные,
/// каналов хватает, валюта одна или на бирже есть сделка или возврат: стаканы не трогаем. Ошибок нет.
pub fn wrong_seats(core: &Core, venue: &VenueId, (pairs, loaded): &Want) -> Option<chrono::DateTime<chrono::Utc>> {
    if loaded.is_empty() {
        return None;
    }
    let main = venue_quotes::base(&core.inner.deps.settings, At { venue: Some(&venue.0), coin: None }).ok()?;
    let listed = {
        let m = crate::market_rd!(core.inner.market);
        let cut = |p: &Pair| m.no_channel(venue, &p.ticker, p.cash()).is_some();
        // Вторая пара монеты — последняя группа (others). Деньги биржи — не монета: пара двух её валют — обмен, она стоит первой и канал держит
        // по праву (критик О4/О5, О1: иначе биржа подписывалась бы заново на каждый приход справочника).
        let coin = |p: &Pair| p.ticker != main && !loaded.contains(&p.ticker);
        let second = |p: &Pair| !p.cash().is_base() && coin(p) && m.pair(venue, &p.ticker, &Cash::Base).is_some();
        let seated = |p: &Pair| m.pair(venue, &p.ticker, p.cash()).is_some_and(|s| s.online) && !cut(p);
        let wrong = pairs.iter().any(|p| cut(p) && !second(p)) && pairs.iter().any(|p| second(p) && seated(p));
        if wrong { m.pairs_loaded_at(venue) } else { None }
    };
    listed.filter(|_| super::feed_hold::pairs(core, venue).is_empty())
}

/// Складывает части списка: пара биржи (тикер и валюта) — один раз, на первом месте; монета — из прежнего списка, если она там есть (с
/// адресом и сетью). Порядок прежнего списка не меняется. Ошибок нет.
fn join(first: Vec<Pair>, main: Vec<Pair>, more: Vec<Pair>) -> Vec<Pair> {
    let key = |p: &Pair| (p.ticker.clone(), p.cash().clone());
    let rich: std::collections::HashMap<_, _> = main.iter().rev().map(|p| (key(p), p.clone())).collect();
    let mut seen = HashSet::new();
    let first = first.into_iter().map(|p| rich.get(&key(&p)).cloned().unwrap_or(p));
    first.chain(main).chain(more).filter(|p| seen.insert(key(p))).collect()
}

/// Монеты подписки DEX: те, у которых ни на одной бирже нет торгуемой пары к основной валюте, — после остальных. Принимает: ядро,
/// прежний список. Возвращает: пары и сколько монет подписано только ради второй валюты. Ошибок нет.
pub(super) fn dex(core: &Core, list: Vec<Asset>) -> (Vec<Pair>, usize) {
    let coins = rd(&core.inner.coins);
    let market = crate::market_rd!(core.inner.market);
    let new: HashSet<&Asset> = coins
        .iter()
        .filter(|c| c.presence.iter().any(|p| !p.more.is_empty()))
        .filter(|c| !c.presence.iter().any(|p| p.info.is_some() && market.spot_pair(&p.venue, &p.ticker, &Cash::Base)))
        .map(|c| &c.asset)
        .collect();
    let (new, old): (Vec<Asset>, Vec<Asset>) = list.into_iter().partition(|a| new.contains(a));
    let n = new.len();
    (base(old.into_iter().chain(new).collect()), n)
}

/// Хвост строки журнала о подписке: сколько пар и монет добавила вторая валюта (проект, 9.7); у DEX — и сколько пулов у этих монет уже
/// известно. Второй валюты нет — пусто, строка прежняя. Принимает: ядро, площадку, подписку. Ошибок нет.
pub(super) fn note(core: &Core, venue: &VenueId, (pairs, loaded): &Want) -> String {
    let named = pairs.iter().filter(|p| !p.cash().is_base()).count();
    if named > 0 {
        return format!(" — пар {}, из них к другим валютам {named} ({}); без второй валюты — {}", pairs.len(), loaded.join(", "), pairs.len() - named);
    }
    if !super::daily_venue::is_dex(core, &venue.0) {
        return String::new();
    }
    let (_, new) = dex(core, pairs.iter().map(|p| p.asset().clone()).collect());
    if new == 0 {
        return String::new();
    }
    let market = crate::market_rd!(core.inner.market);
    let pools = |list: &[Pair]| {
        let coins: HashSet<_> = list.iter().filter_map(|p| p.contract).collect();
        market.pools_of(venue, &coins)
    };
    let old = pairs.len() - new;
    format!(", из них {new} — только ради второй валюты бирж; известных пулов {} (без второй валюты — {})", pools(pairs), pools(&pairs[..old]))
}
