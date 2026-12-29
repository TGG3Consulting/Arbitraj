//! Файл: venues/bsc_dex/quote/size_memory/entry.rs
//! Что делает: решение 642 — два входа памяти подбора: котировка точки (quote) и её доля глубины (fills). Начало у них общее
//! (give): отпечаток и опора короба ставятся до счёта, какой бы из двух ни шёл первым. Памяти нет (настройка, не подбор,
//! активный внешний источник, вход не отследить) — обычный метод площадки.
//! Кто вызывает: venue.rs (quote_for_size, quote_fills_for_size).
//! От чего зависит: size_memory/{mod, tally}.rs, quote/{mod, fills, vista_pricing}.rs, rfq_active.rs, gateway/{quote_purpose,
//! urgency}.rs.
//! Настройки: через mod.rs — dex.size_quote_memory [площадка DEX].

use rust_decimal::Decimal;

use super::{Memory, begin, mode, tally};
use crate::core::types::{Asset, Quote, Side};
use crate::gateway::contract::Venue;
use crate::gateway::errors::GatewayResult;
use crate::gateway::quote_purpose::{self, Who};
use crate::gateway::urgency::{self, Urgency};
use crate::venues::bsc_dex::quote::{Quoting, fills::fast, vista_pricing};
use crate::venues::bsc_dex::{BscDex, rfq_active};

/// Что делает: начало любого счёта точки подбора — опора короба и память. Принимает: адаптер, монету, сторону. Возвращает:
/// None — памяти нет, вызывающий идёт обычным методом площадки. Ошибок нет.
fn give(v: &BscDex, asset: &Asset, side: Side) -> Option<(Quoting, Memory)> {
    let p = &v.p;
    mode(&p.ctx)?;
    let q = p.quoting();
    let ours =
        quote_purpose::who() == Who::Size && !p.ctx.universe && !vista_pricing::cash_market(p);
    let memory = begin(&q, asset.contract.filter(|_| ours)?)?;
    (!rfq_active::of_coin(p, asset, Some(side))).then_some((q, memory))
}

/// Что делает: котировка точки подбора объёма (контракт quote_for_size). Принимает: адаптер, монету, сторону, количество.
/// Возвращает и ошибки: как quote площадки.
pub(in crate::venues::bsc_dex) async fn quote(
    v: &BscDex,
    asset: &crate::core::types::Pair,
    side: Side,
    qty: Decimal,
) -> GatewayResult<Quote> {
    let Some((q, memory)) = give(v, asset, side) else {
        return v.quote(asset, side, qty).await;
    };
    let class = urgency::is_set().unwrap_or(Urgency::Quote);
    urgency::scope(class, Box::pin(pools(&q, asset, side, qty, memory))).await
}

/// Что делает: исполнимость точки подбора — доля глубины (контракт quote_fills_for_size). Принимает: как quote. Возвращает
/// и ошибки: как quote_fills площадки.
pub(in crate::venues::bsc_dex) async fn fills(
    v: &BscDex,
    asset: &crate::core::types::Pair,
    side: Side,
    qty: Decimal,
) -> GatewayResult<Decimal> {
    let Some((q, memory)) = give(v, asset, side) else {
        return v.quote_fills(asset, side, qty).await;
    };
    let class = urgency::is_set().unwrap_or(Urgency::Quote);
    urgency::scope(class, Box::pin(depth(&q, asset, side, qty, memory))).await
}

/// Проверки до счёта — те же и в том же порядке, что у Quoting::quote и Quoting::fills. Ошибки: как у них.
fn ready(q: &Quoting) -> GatewayResult<()> {
    q.swap_mode()?;
    q.heads.fresh(&q.ctx)?;
    q.lag.check(&q.ctx)
}

/// Котировка пулов с памятью: шаги Quoting::quote. Ошибки: как у него.
async fn pools(
    q: &Quoting,
    asset: &Asset,
    side: Side,
    qty: Decimal,
    m: Memory,
) -> GatewayResult<Quote> {
    ready(q)?;
    q.priced_by(asset, side, qty, m).await
}

/// Исполнимость с памятью: шаги Quoting::fills. Быстрый ответ короб не наполняет, но отпечаток уже стоил времени — в сводку.
/// Ошибки: как у него.
async fn depth(
    q: &Quoting,
    asset: &Asset,
    side: Side,
    qty: Decimal,
    m: Memory,
) -> GatewayResult<Decimal> {
    ready(q)?;
    if fast(q, asset, side, qty).await? {
        let look = m.took;
        tally::note(
            &q.ctx,
            tally::Note {
                look,
                ..Default::default()
            },
        );
        return Ok(qty);
    }
    let full = q.priced_by(asset, side, qty, m).await;
    full.map(|x| x.fillable_qty)
}
