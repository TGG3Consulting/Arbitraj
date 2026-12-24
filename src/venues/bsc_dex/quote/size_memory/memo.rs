//! Файл: venues/bsc_dex/quote/size_memory/memo.rs
//! Что делает: решение 642 — одна котировка подбора у памяти: перед счётом маршрута (enter) — отпечаток входов, поиск
//! объёма и опорный отпечаток короба подбора; после счёта (settle) — повторный отпечаток, сверка (check), запись.
//! Правила «когда запоминать» — в шапке mod.rs.
//! Кто вызывает: quote/market_selection.rs, tests/size_quote_memory_642.rs.
//! От чего зависит: size_memory/{mod, stamp, book, tally}.rs, gateway/calc_share.rs, quote/routing.rs (Input).
//! Настройки: dex.size_quote_memory (через mode).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::{Quote, Side};
use crate::gateway::calc_share;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::venues::bsc_dex::quote::{Quoting, routing::Input};

use super::book::{self, Call, Frame, Whose};
use super::stamp::Stamp;
use super::{Mode, OFFER, mode, tally};

/// Отпечатки на момент первого допуска пулов в коробе подбора: по (площадка, кошелёк, монета).
type Bases = Mutex<HashMap<(&'static str, Option<String>, Address), Option<Arc<Stamp>>>>;

/// Котировка подбора, которой можно пользоваться памятью.
pub struct Memo {
    mode: Mode,
    whose: Whose,
    frame: Arc<Frame>,
    qty: Decimal,
    /// Короб подбора наполнен на этих же входах.
    steady: bool,
    found: Option<Arc<Quote>>,
    look: Duration,
    calc: Instant,
}

/// Что делает: перед счётом маршрута — отметить начало короба подбора и найти объём в памяти. Принимает: котировку
/// площадки, расчёта (цена газа закреплена), входные данные, сравнение одиночных пулов, нативную сторону. Возвращает:
/// None — считать как всегда (память выключена, не подбор, входы сменились или не отслеживаются). Ошибок нет.
pub fn enter(
    q: &Quoting,
    pick: &Quoting,
    i: &Input,
    single: bool,
    native: bool,
) -> Option<Box<Memo>> {
    let mode = mode(&q.ctx)?;
    if q.frozen_head.is_some() || q.pinned.is_some() || q.route_fresh.is_some() {
        return None;
    }
    let t = Instant::now();
    let offer = OFFER.try_with(Arc::clone).ok();
    let now = offer
        .as_ref()
        .and_then(|_| Stamp::take(q, i.coin))
        .map(Arc::new);
    let share = calc_share::current().filter(|s| s.reuse());
    let base = share.map(|s| {
        let all = s.get_or_put("bsc_dex.size_memory", Bases::default);
        let mut all = all.lock().unwrap_or_else(|p| p.into_inner());
        let key = (q.ctx.place.id, q.ctx.account.clone(), i.coin);
        all.entry(key)
            .or_insert_with(|| now.clone().or_else(|| Stamp::take(q, i.coin).map(Arc::new)))
            .clone()
    });
    let stamp = now.filter(|n| offer.is_some_and(|o| *o == **n))?;
    let steady = base.is_none_or(|b| b.is_some_and(|b| *b == *stamp));
    let extra = |gas| pick.gas.extra(&pick.ctx, gas, 1).ok();
    let call = Call {
        ticker: i.asset.ticker.clone(),
        chain: format!("{:?}", i.asset.chain),
        usdt_ticker: i.usdt_ticker.clone(),
        taxes: i.taxes.clone(),
        coin_dec: i.coin_dec,
        usdt_dec: i.usdt_dec,
        mids: i.mids.clone(),
        gas: i.gas,
        plan_gas: pick.plan_gas,
        base: pick.gas.known(),
        tariff: [extra(0), extra(1_000_000)],
        flags: [
            i.smart,
            single,
            native,
            pick.exec_quote,
            pick.checks.path_sale(),
        ],
    };
    let frame = Arc::new(Frame { stamp, call });
    let whose = (
        q.ctx.place.id,
        q.ctx.account.clone(),
        i.coin,
        i.side == Side::Sell,
    );
    let found = book::get(&whose, &frame, i.qty);
    let look = t.elapsed();
    Some(Box::new(Memo {
        mode,
        whose,
        frame,
        qty: i.qty,
        steady,
        found,
        look,
        calc: Instant::now(),
    }))
}

impl Memo {
    /// Готовый ответ (режим on): время котировки — сейчас, входы те же. None — считать. Ошибок нет.
    pub fn answer(&self) -> Option<Quote> {
        let q = self.found.as_ref().filter(|_| self.mode == Mode::On)?;
        Some(Quote {
            at: chrono::Utc::now(),
            ..(**q).clone()
        })
    }

    /// Что делает: после счёта — сверить с памятью (check), запомнить (входы те же, см. шапку), учесть. Принимает:
    /// котировку площадки, итог. Ошибок нет.
    pub fn settle(self, q: &Quoting, raw: &GatewayResult<Quote>) {
        let (whose, frame, qty) = (self.whose, self.frame, self.qty);
        let mut n = tally::Note {
            hit: self.found.is_some(),
            look: self.look,
            ..Default::default()
        };
        if self.mode == Mode::On && n.hit {
            return tally::note(&q.ctx, n);
        }
        n.calc = Some(self.calc.elapsed());
        let t = Instant::now();
        let same = self.steady && Stamp::take(q, whose.2).is_some_and(|s| s == *frame.stamp);
        n.moved = !same;
        if same {
            n.wrong = self
                .found
                .as_deref()
                .and_then(|had| differs(had, raw))
                .map(|what| {
                    let side = if whose.3 {
                        "продажа"
                    } else {
                        "покупка"
                    };
                    format!("{} {side}: {what}", frame.call.ticker)
                });
            if let Ok(fresh) = raw.as_ref()
                && (self.found.is_none() || n.wrong.is_some())
            {
                n.kept = true;
                book::put(whose, frame, qty, fresh.clone());
            }
        }
        n.look += t.elapsed();
        tally::note(&q.ctx, n);
    }
}

/// Имена полей, по которым расчёт разошёлся с памятью (время котировки не сравнивается); None — равны побитово или
/// расчёт брошен (не NoRoute). Ошибок нет.
fn differs(had: &Quote, raw: &GatewayResult<Quote>) -> Option<String> {
    let fresh = match raw {
        Ok(q) => serde_json::to_value(Quote {
            at: had.at,
            ..q.clone()
        })
        .ok()?,
        Err(e) if e.code == ErrorCode::NoRoute => return Some("маршрута нет".into()),
        Err(_) => return None,
    };
    let had = serde_json::to_value(had).ok()?;
    let names: Vec<&str> = fresh
        .as_object()?
        .iter()
        .filter(|(k, v)| had.get(k) != Some(v))
        .map(|(k, _)| k.as_str())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}
