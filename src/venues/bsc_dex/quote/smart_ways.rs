//! Файл: venues/bsc_dex/quote/smart_ways.rs
//! Что делает: кандидаты деления умного маршрута (решения 38, 52): пулы DEX умного роутера (dex.universal_router = smart.universal_router, families::smart_ok) с USDT (монета с налогом — только V2)
//! и по каждой промежуточной монете одна лучшая пара пулов того же DEX умного роутера; расчёт кандидата на количество.
//! Кто вызывает: quote/smart.rs.
//! От чего зависит: quote/direct.rs, quote/via.rs, quote/via_pools.rs, quote/select.rs, quote/path.rs, pools/families.rs.
//! Настройки: через вызываемые — см. их шапки.

use rust_decimal::Decimal;

use crate::core::types::Side;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::pools::families::smart_ok;
use super::super::pools::mids::Mid;
use super::super::pools::registry::Entry;
use super::Quoting;
use super::direct::{self, Candidate};
use super::path::Path;
use super::pool_tax;
use super::select::{self, Usable};
use super::via::{Ok2, Via};

/// Кандидат деления: один пул с USDT или пара пулов через промежуточную монету.
pub enum Way {
    One(Box<(Entry, Usable)>),
    Two(Box<(Mid, u8, Ok2, Ok2)>),
}

/// Кандидат и сколько монет ему уже отдано.
pub struct Slot {
    pub way: Way,
    pub qty: Decimal,
    pub got: Option<Path>,
}

/// Пулы DEX умного роутера с USDT, пригодные для умного маршрута. Возвращает: кандидаты и причины отказа по остальным.
pub fn pools(q: &Quoting, entries: &[Entry], side: Side, usdt_dec: u8) -> (Vec<Way>, Vec<String>) {
    let mut ok = Vec::new();
    let mut why = Vec::new();
    for e in entries.iter().filter(|e| smart_ok(&q.ctx, e.family)) {
        // Решение 39 по налогу пула (решение 146): пул с налогом стороны > 0 в умном маршруте — только V2.
        match select::usable(q, e, side, usdt_dec).and_then(|u| pool_tax::v2_only(e, &u).map(|_| u))
        {
            Ok(u) => ok.push(Way::One(Box::new((e.clone(), u)))),
            Err(w) => why.push(format!("{}: {w}", e.family.title)),
        }
    }
    (ok, why)
}

/// Пары через промежуточные монеты: по каждой — лучшая пара пулов DEX умного роутера (smart_ok) на весь объём.
/// Причины — в why.
pub fn pairs(v: &Via<'_>, mids: &[(Mid, u8)], qty: Decimal, why: &mut Vec<String>) -> Vec<Way> {
    let pcs = |e: &Entry| smart_ok(&v.q.ctx, e.family);
    // Решение 770: одиночный пул, записанный стороной R, — только при продаже за R.
    let mut out: Vec<Way> = v.turned(&pcs, why).into_iter().map(|p| Way::One(Box::new(p))).collect();
    for (m, dec) in mids {
        let (p1, p2) = match v.pools(m, &pcs) {
            Ok(x) => x,
            Err(w) => {
                why.push(w);
                continue;
            }
        };
        let mut best: Option<(Path, Ok2, Ok2)> = None;
        for a in &p1 {
            for b in &p2 {
                if let Ok(p) = v.calc(m, *dec, a, b, qty)
                    && best
                        .as_ref()
                        .is_none_or(|x| super::via_pools::better(&p, &x.0, v.side))
                {
                    best = Some((p, a.clone(), b.clone()));
                }
            }
        }
        match best {
            Some((_, a, b)) => out.push(Way::Two(Box::new((m.clone(), *dec, a, b)))),
            None => why.push(format!("через {}: пара пулов не исполняет объём", m.ticker)),
        }
    }
    out
}

/// Расчёт кандидата на количество. Ошибки: как у direct::calc / via::calc.
pub fn calc(v: &Via<'_>, w: &Way, qty: Decimal) -> GatewayResult<Path> {
    match w {
        Way::One(x) if x.0.coin != v.coin => v.single(x, qty),
        Way::One(x) => {
            let (e, u) = (&x.0, &x.1);
            // Решение «335 (лесенка влияния)»: допуск с влиянием крючка, применённым на входе этого расчёта.
            let (swapped, coins, usdt, u) =
                direct::calc_u(&v.q.ctx, e, u, v.side, qty, (v.coin_dec, v.usdt_dec))?;
            if !swapped.complete {
                return Err(v
                    .q
                    .ctx
                    .err(ErrorCode::NoRoute, "пул не исполняет шаг целиком"));
            }
            let c = Candidate {
                entry: e.clone(),
                usable: u,
                swapped,
                coins,
                usdt,
            };
            Path::one(&v.q.ctx, c, v.side, (v.coin_dec, v.usdt_dec))
        }
        Way::Two(x) => v.calc(&x.0, x.1, &x.2, &x.3, qty),
    }
}
