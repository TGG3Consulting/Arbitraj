//! Файл: venues/bsc_dex/pools/yield_basis_order.rs
//! Что делает: решение 581 (Б1) — формула YieldBasis перед сделкой без новых запросов: геттеры cryptopool и его политики
//! (pools/yield_basis_crypto.rs, pools/yield_basis_policy.rs calls) или AMM и пула залога VirtualPool (pools/yield_basis_virtual.rs) едут
//! попутчиком лесенки get_dy (pools/order_read.rs Rider). Из фона — только что сверено раз: код политики. Проверка в той
//! же пачке: MATH() и VIEW() — известное поколение, POLICY() — адрес, чей код сверил фон. Фона нет, политика сменилась,
//! ответ не влез или откатился — лесенка. Сторона exact — как в фоне: совпала до wei со всеми точками этого чтения.
//! Кто вызывает: pools/yield_basis_quotes.rs (load).
//! От чего зависит: pools/{order_read, yield_basis, yield_basis_crypto, yield_basis_policy, yield_basis_virtual}.rs.
//! Настройки: dex.load_batch (через Rider), dex.quoter_max_diff_pct (порог годной точки), dex.multicall3.

use alloy_primitives::Bytes;

use crate::core::types::PoolState;
use crate::core::types::yield_basis::Preview;
use crate::core::types::yield_basis_crypto::Fee;

use super::super::ctx::Ctx;
use super::order_read::Rider;
use super::registry::Entry;
use super::yield_basis::{self as y, YieldBasisMarket};
use super::{yield_basis_crypto as crypto, yield_basis_policy as policy, yield_basis_virtual as virt};

/// Причины потери формулы.
const CUT: &str = "чтения формулы не влезли в пачку лесенки (dex.load_batch) или откатились";
const MOVED: &str = "сменилось поколение или POLICY() пула — код новой политики фон ещё не сверил";
const DIFFERS: &str = "формула не совпала с точками лесенки";

/// Превью из состояния записи. Ошибок нет.
fn preview(bg: &PoolState) -> Option<&Preview> {
    match bg {
        PoolState::YieldBasisPool(p) => Some(p),
        _ => None,
    }
}

/// Попутные вызовы по фоновому состоянию; пусто — формулы в фоне нет. Ошибок нет.
pub(super) fn ask(ctx: &Ctx, m: YieldBasisMarket, bg: Option<&PoolState>) -> Rider {
    let mut r = Rider::default();
    let Some(p) = bg.and_then(preview) else {
        return r;
    };
    if let (0, Some(c)) = (m.role, &p.crypto) {
        r.push(crypto::calls(m.cryptopool));
        if let Fee::V3(Some(set)) = &c.fee
            && let Ok(more) = policy::calls(ctx, set.address)
        {
            r.push(more);
        }
    } else if m.role == 2 && p.virtual_pool.is_some() {
        r.push(y::state_calls(m.lev()));
        r.push(virt::pool_calls(m));
    }
    r
}

/// Ответы [from, to) без откатов. None — не все пришли. Ошибок нет.
fn rows(r: &Rider, from: usize, to: usize) -> Option<Vec<Bytes>> {
    r.rows().get(from..to)?.iter().map(|b| b.clone().ok()).collect()
}

/// Превью с формулой из ответов попутчика. Ошибка — причина, почему формулы нет.
fn filled(ctx: &Ctx, m: YieldBasisMarket, was: &Preview, r: &Rider, p: &Preview) -> Result<Preview, &'static str> {
    if m.role == 2 {
        let amm = y::state(ctx, m.lev(), &rows(r, 0, 10).ok_or(CUT)?).map_err(|_| CUT)?;
        let v = virt::parse(amm, &rows(r, 10, 13).ok_or(CUT)?).map_err(|_| CUT)?;
        return Ok(virt::with(ctx, p.clone(), v));
    }
    let (mut c, target) = crypto::parse(ctx, r.rows().get(..13).ok_or(CUT)?).map_err(|_| MOVED)?;
    if let Some(a) = target {
        let known = was.crypto.as_ref().is_some_and(|w| matches!(&w.fee, Fee::V3(Some(set)) if set.address == a));
        if !known {
            return Err(MOVED);
        }
        let set = policy::parse(a, &rows(r, 13, 19).ok_or(CUT)?).map_err(|_| CUT)?;
        c.fee = Fee::V3(Some(Box::new(set)));
    }
    Ok(crypto::with(ctx, p.clone(), c))
}

/// Превью перед сделкой: с формулой, если она собралась; потеря — в журнал (order_read::lost). Ошибок нет.
pub(super) fn attach(ctx: &Ctx, m: YieldBasisMarket, bg: Option<&Entry>, r: &Rider, p: Preview) -> Preview {
    let Some(e) = bg else {
        return p;
    };
    let Some(was) = preview(&e.pool.state).filter(|w| w.crypto.is_some() || w.virtual_pool.is_some()) else {
        return p;
    };
    let (out, why) = match filled(ctx, m, was, r, &p) {
        Ok(n) => (n, DIFFERS),
        Err(why) => (p, why),
    };
    let full = |p: &Preview| p.exact.map(|x| x.then_some(0));
    super::order_read::lost(ctx, e, (full(was), full(&out)), why, r.cut() && why == CUT);
    out
}
