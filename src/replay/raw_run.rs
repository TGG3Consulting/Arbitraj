//! Файл: replay/raw_run.rs
//! Что делает: прогон сырого журнала бирж: лента (raw_read.rs) → разбор кодом адаптеров (raw_venue.rs) → состояние
//! рынка ядра (core/market_state.rs MarketState::apply: SpotPairs, стаканы) и справочник сетей → фильтр монет
//! (raw_filter.rs) на каждом изменении входов фильтра и настроек → сигнал направлений биржа → биржа (raw_eval.rs) на
//! каждом кадре стакана. Настройки — на момент строки (raw_settings.rs). Результат — JSON lines (raw_out.rs):
//! «filter» — смена вердикта монеты, «signal» — смена состояния направления. Ни одного обращения к сети.
//! Кто вызывает: bin/raw_replay.rs, tests/raw_replay.rs.
//! От чего зависит: replay/raw_*.rs, core (market_state, registry_build, gateway events).
//! Настройки: venue.enabled (биржи справочника) и всё, что читают вызываемые.

use std::collections::{BTreeMap, HashMap};

use serde_json::json;

use crate::core::market_state::MarketState;
use crate::core::registry_build::Networks;
use crate::gateway::events::MarketEvent;

use super::raw_eval::Eval;
use super::raw_out::Out;
use super::raw_read::Merged;
use super::raw_settings::Timeline;
use super::raw_state::Run;
use super::raw_venue::{Decoded, Parser};

/// Что делает: прогон. Принимает: ленту, историю настроек, поток результата. Возвращает: число строк ленты.
/// Ошибки: настройки, запись.
pub async fn run(
    mut feed: Merged,
    mut tl: Timeline,
    out: Box<dyn std::io::Write>,
    venues: &[String],
) -> Result<u64, String> {
    let mut out = Out::new(out)?;
    let mut parsers = BTreeMap::new();
    for v in venues {
        match Parser::of(v) {
            Some(p) => {
                parsers.insert(v.clone(), p);
            }
            None => out.line(json!({ "k": "no_input", "what": format!("{v}: разбор этой биржи в прогоне не сделан"), "where": "src/replay/raw_venue.rs" }))?,
        }
    }
    let Some(first) = feed.next_line() else {
        out.finish(json!({ "k": "summary", "lines": 0 }))?;
        return Ok(0);
    };
    let mut r = Run {
        store: tl.store_at(first.t).await?,
        parsers,
        market: MarketState::default(),
        nets: Networks::new(),
        verdicts: HashMap::new(),
        dirs: HashMap::new(),
        eval: Eval::default(),
        lines: 0,
    };
    let mut next_change = tl.next_change_after(first.t);
    let mut line = Some(first);
    while let Some(l) = line {
        if next_change.is_some_and(|c| l.t >= c) {
            r.store = tl.store_at(l.t).await?;
            next_change = tl.next_change_after(l.t);
            r.filter(l.t, &mut out)?;
        }
        r.lines += 1;
        r.eval
            .conn_seen
            .insert((l.venue.clone(), l.conn.clone()), l.t);
        let Some(p) = r.parsers.get_mut(&l.venue) else {
            line = feed.next_line();
            continue;
        };
        let mut refilter = false;
        let mut booked = vec![];
        for d in p.decode(&l, &r.store) {
            match d {
                Decoded::Pairs(ev) => {
                    let _ = r.market.apply(*ev);
                    refilter = true;
                }
                Decoded::Networks(list) => {
                    r.merge_nets(&l.venue, list);
                    refilter = true;
                }
                Decoded::Book(b) => {
                    let key = (l.venue.clone(), b.asset.ticker.clone());
                    refilter |= r.market.book_raw(&b.venue, &b.asset.ticker, &crate::core::types::Cash::Base).is_none();
                    r.eval.pair_seen.insert(key.clone(), (l.conn.clone(), l.t));
                    let _ = r.market.apply(MarketEvent::Book(b));
                    booked.push(key);
                }
                Decoded::Fee(x) => r.eval.fee(&l.venue, x),
                Decoded::NoInput(t) => out.note(t),
                Decoded::Skip => {}
            }
        }
        if refilter {
            r.filter(l.t, &mut out)?;
        }
        for k in booked {
            let list = r.dirs.get(&k).cloned().unwrap_or_default();
            for d in &list {
                r.eval.eval(&r.store, &r.market, d, l.t, &mut out)?;
            }
        }
        line = feed.next_line();
    }
    let fees: BTreeMap<_, _> = r
        .eval
        .fees
        .iter()
        .map(|(v, f)| {
            (
                v.clone(),
                f.as_ref()
                    .map(|x| x.to_string())
                    .unwrap_or_else(|e| e.clone()),
            )
        })
        .collect();
    out.finish(json!({ "k": "summary", "lines": r.lines, "broken_files": feed.broken_files, "fees": fees }))?;
    Ok(r.lines)
}
