//! Файл: replay/raw_filter.rs
//! Что делает: фильтр монет биржа ↔ биржа на момент — тем же кодом ядра: справочник core/registry_build.rs build
//! (присутствие на бирже — core/presence.rs cex, свежесть пар — core/pairs_fresh.rs check), поля биржа ↔ биржа как в
//! core/rebuild_blacklist.rs:40-56 (cex_cex — решение 118; cex_cex_off, cex_cex_deny — core/cex_link.rs on, deny_pairs,
//! решения 214/249), ручная отметка чёрного списка — core/blacklist.rs manual/reason, направления — CoinEntry::directions.
//! Нет входа (журнал бирж их не содержит): проверки налогов DEX (замер налога перевода transfer_tax::measured и блок
//! по налогам) — монета считается без замера и без блока по налогам; см. docs/notes/raw-replay.md.
//! Кто вызывает: replay/raw_run.rs.
//! От чего зависит: core (registry_build, pairs_fresh, cex_link, blacklist, transfer_tax, market_state), settings.
//! Настройки: venue.quote_asset, venue.bsc_network, venue.symbols_stale_s, venue.cex_cex, venue.cex_cex_deny,
//! cex_cex.untaxed_ok, coin.blocked (через вызываемые функции ядра).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::core::market_state::MarketState;
use crate::core::registry::CoinEntry;
use crate::core::registry_build::{self, Inputs, Networks};
use crate::core::types::{BlockReason, CoinBlock, VenueId};
use crate::core::{blacklist, cex_link, pairs_fresh, transfer_tax};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;
use crate::settings::store::Store;

/// Что делает: справочник монет бирж на момент. Принимает: настройки, рынок, сети, биржи, «сейчас».
/// Возвращает: монеты с полями биржа ↔ биржа. Ошибок нет (причины — в полях монет).
pub fn coins(
    s: &Store,
    market: &MarketState,
    nets: &Networks,
    venues: &[VenueId],
    now: DateTime<Utc>,
) -> Vec<CoinEntry> {
    let kinds: Vec<(VenueId, VenueKind)> =
        venues.iter().map(|v| (v.clone(), VenueKind::Cex)).collect();
    let mut quote = HashMap::new();
    let mut bsc = HashMap::new();
    let mut fresh = HashMap::new();
    for v in venues {
        let at = At {
            venue: Some(&v.0),
            coin: None,
        };
        if let Ok(q) = crate::settings::venue_quotes::base(s, at) {
            quote.insert(v.clone(), q.into());
        }
        if let Ok(n) = s.text("venue.bsc_network", at) {
            bsc.insert(v.clone(), n);
        }
        fresh.insert(
            v.clone(),
            pairs_fresh::check(market, v, &pairs_fresh::limit(s, v), now),
        );
    }
    let pool_ok = |_: &crate::core::types::Pool| -> Result<(), String> { Ok(()) };
    let intermediate = HashMap::new();
    let inp = Inputs {
        venues: &kinds,
        networks: nets,
        usdt: None,
        quote: &quote,
        bsc_network: &bsc,
        pairs_fresh: &fresh,
        market,
        pool_ok: &pool_ok,
        intermediate: &intermediate,
        native: None,
    };
    let mut coins = registry_build::build(&inp);
    let untaxed_ok = transfer_tax::untaxed_ok(s);
    for c in coins.iter_mut() {
        // rebuild_blacklist.rs:41-56; замер налога перевода (measured) — нет входа, т. е. None.
        let cexes = c.presence.iter().filter(|p| p.info.is_some()).count();
        c.cex_cex = (cexes >= 2 && !untaxed_ok).then(|| transfer_tax::UNMEASURED.to_string());
        c.cex_cex_off = c
            .presence
            .iter()
            .filter(|p| p.info.is_some() && !cex_link::on(s, &p.venue.0))
            .map(|p| p.venue.clone())
            .collect();
        c.cex_cex_deny = cex_link::deny_pairs(s, &c.presence);
        let tickers: Vec<&str> = c.presence.iter().map(|p| p.ticker.as_str()).collect();
        let manual = blacklist::manual(s, &c.asset, &tickers);
        match blacklist::reason(manual, &[], &Err("нет входа".into())) {
            Ok(Some(reason)) => {
                c.block = Some(CoinBlock {
                    asset: c.asset.clone(),
                    reason,
                    since: now,
                })
            }
            Ok(None) => {}
            Err(e) => c.problem = Some(e),
        }
    }
    coins
}

/// Что делает: ключ монеты (как registry_build: адрес или «тикер@биржа»). Принимает: монету. Ошибок нет.
pub fn key(c: &CoinEntry) -> String {
    match c.asset.contract {
        Some(a) => a.to_string(),
        None => {
            let v = c
                .presence
                .first()
                .map(|p| p.venue.0.as_str())
                .unwrap_or_default();
            format!("{}@{v}", c.asset.ticker)
        }
    }
}

/// Что делает: вердикт фильтра монеты: прошла (есть направления биржа → биржа), направления, причины отказа.
/// Принимает: монету. Возвращает: JSON без времени. Ошибок нет.
pub fn verdict(c: &CoinEntry) -> Value {
    let dirs: Vec<String> = c
        .directions()
        .iter()
        .map(|d| format!("{}>{}", d.buy_on.0, d.sell_on.0))
        .collect();
    let mut why: Vec<String> = vec![];
    for p in &c.presence {
        for e in &p.excluded {
            why.push(format!(
                "{}: {}",
                p.venue.0,
                serde_json::to_string(e).unwrap_or_default()
            ));
        }
    }
    if let Some(w) = &c.cex_cex {
        why.push(w.clone());
    }
    for v in &c.cex_cex_off {
        why.push(format!("venue.cex_cex = нет у {}", v.0));
    }
    for (a, b) in &c.cex_cex_deny {
        why.push(format!("venue.cex_cex_deny: {}>{}", a.0, b.0));
    }
    if let Some(b) = &c.block {
        let manual = matches!(b.reason, BlockReason::Manual { .. });
        why.push(if manual {
            "чёрный список: вручную (coin.blocked)".into()
        } else {
            format!("{:?}", b.reason)
        });
    }
    if let Some(p) = &c.problem {
        why.push(p.clone());
    }
    json!({ "coin": key(c), "ticker": c.asset.ticker, "pass": !dirs.is_empty(), "dirs": dirs, "why": why })
}
