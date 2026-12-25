//! Файл: venues/bsc_dex/pools/universe_thin.rs
//! Что делает: решение 669 — подключённые пулы вселенной, которые спят в реестре (Entry.asleep: источник событий ws, мелкие в обе
//! стороны, depth.rs): слушается только добавление ликвидности, поэтому обмен, принёсший деньги, не виден. По деньгам мелкий пул от
//! глубокого не отличить (глубина считается в полосе цены), а полное чтение дорого, поэтому:
//! - круг дёшево читает деньги пула (те же два вызова, что предотбор) и сравнивает с прошлым кругом, у пары V2 при первой
//!   встрече — с резервами реестра; не изменились — пул прежний;
//! - изменились деньги или курс монеты (ступень STEP), и на одной из сторон не меньше порога (или суммы пробы, если она меньше) — пул в universe_risen.rs: его пачка
//!   перечитает его целиком и решит по прежнему правилу глубины. Прочие виды при первой встрече считаются изменившимися.
//!
//! При источнике receipts пулы не спят — список пуст. Память — 16 байт на такой пул и служебное таблицы.
//! Кто вызывает: pools/universe_asleep.rs. От чего зависит: pools/{universe_attach (reference), universe_screen (money), universe_store,
//! universe_risen, registry}.rs, num.rs. Настройки: dex.min_pool_liquidity_usd, check.probe_usdt [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::core::types::{PoolRef, PoolState};
use crate::gateway::errors::GatewayResult;

use super::super::num;
use super::super::parts_universe::Universe;
use super::universe_asleep_lap::Lap;
use super::universe_attach::reference;
use super::universe_screen;
use super::universe_store::{ON, UniPool, db, internal};

/// Деньги пулов на прошлом круге: отпечаток пула → отпечаток двух сторон и ступени стоимости.
pub type Seen = HashMap<u64, u64>;

/// Во сколько раз должна измениться стоимость при прежних остатках, чтобы пул перечитали: курс дрожит всегда.
const STEP: f64 = 1.2;

fn mark(x: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    x.hash(&mut h);
    h.finish()
}

/// Подключённые спящие. Ошибок нет.
pub fn list(u: &Universe) -> HashSet<PoolRef> {
    u.reg.snapshot().iter().filter(|e| e.valid && e.asleep).map(|e| e.pool.reference.clone()).collect()
}

/// Круг по ним (см. шапку). Ошибок нет: сбой базы или узла — в счёт круга.
pub(super) async fn pass(lap: &mut Lap<'_>, thin: HashSet<PoolRef>, seen: &mut Seen) {
    let marks: HashSet<u64> = thin.iter().map(mark).collect();
    seen.retain(|k, _| marks.contains(k));
    let (mut after, mut held) = (String::new(), Vec::new());
    while !thin.is_empty() {
        let (last, rows) = match page(lap, &after).await {
            Ok(x) => x,
            Err(e) => return lap.fail(&e),
        };
        held.extend(rows.into_iter().map(|p| (reference(lap.ctx, &p), p)).filter(|x| thin.contains(&x.0)));
        while held.len() >= lap.step() || (last.is_none() && !held.is_empty()) {
            let part: Vec<(PoolRef, UniPool)> = held.drain(..held.len().min(lap.step())).collect();
            let n = part.len();
            match risen(lap, part, seen).await {
                Ok(list) => lap.risen.add(list),
                Err(e) => lap.fail(&e),
            }
            lap.read(n).await;
        }
        let Some(last) = last else { return };
        after = last;
    }
}

/// Прошедшие предотбор после ключа `after`. Ошибки: Internal — база, разбор.
async fn page(lap: &Lap<'_>, after: &str) -> GatewayResult<(Option<String>, Vec<UniPool>)> {
    let ctx = lap.ctx;
    let rows = db(ctx)?.page(ctx.place.id, ON, after, 500).await.map_err(|e| internal(ctx, ON, e))?;
    let last = rows.last().map(|x| x.0.clone());
    let pools = rows.iter().map(|(k, b)| serde_json::from_str(b).map_err(|e| internal(ctx, k, e)));
    Ok((last, pools.collect::<GatewayResult<_>>()?))
}

/// У кого деньги изменились и их хватает (см. шапку). Ошибки: NotConfigured (порог), узел.
async fn risen(lap: &Lap<'_>, part: Vec<(PoolRef, UniPool)>, seen: &mut Seen) -> GatewayResult<Vec<PoolRef>> {
    let (ctx, u) = (lap.ctx, lap.u);
    let min = ctx.dec("dex.min_pool_liquidity_usd")?;
    let min = ctx.dec("check.probe_usdt").ok().filter(|p| *p > Decimal::ZERO).map_or(min, |p| p.min(min));
    let refs: HashMap<String, PoolRef> = part.iter().map(|(r, p)| (p.key(), r.clone())).collect();
    let pools = part.into_iter().map(|x| x.1).collect();
    let got = universe_screen::money(ctx, lap.at.0, lap.at.1, &u.tokens, pools).await?;
    let mut out = Vec::new();
    for (p, bal) in got.read {
        let (Some(r), Some((a, b))) = (refs.get(&p.key()), bal) else { continue };
        let side = |t, x: Decimal| u.prices.get(&t).and_then(|c| c.checked_mul(x)).unwrap_or_default();
        let usd = side(p.token0, a).max(side(p.token1, b));
        let step = usd.to_f64().filter(|x| *x > 0.0).map_or(0, |x| (x.ln() / STEP.ln()) as i64);
        let now = mark(&(a, b, step));
        let same = match seen.insert(mark(r), now) {
            Some(was) => was == now,
            None => held(u, r) == Some((a, b)),
        };
        if !same && usd >= min {
            out.push(r.clone());
        }
    }
    Ok(out)
}

/// Деньги пары V2 по реестру, целые токены. None — другой вид или decimals неизвестны. Ошибок нет.
fn held(u: &Universe, r: &PoolRef) -> Option<(Decimal, Decimal)> {
    let e = u.reg.entry(r)?;
    let PoolState::V2 { reserve0, reserve1 } = e.pool.state else { return None };
    let whole = |t, x| num::to_decimal(x, u.tokens.decimals_known(t)?);
    whole(e.pool.token0, reserve0).zip(whole(e.pool.token1, reserve1))
}
