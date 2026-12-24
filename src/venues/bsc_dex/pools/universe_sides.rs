//! Файл: venues/bsc_dex/pools/universe_sides.rs
//! Что делает: решение 640-б — какая монета пула вселенной встречная. Раньше ею всегда был token1: если token0 — WETH, встречной
//! становилась редкая монета, и курса у пула не было никогда. С курсом с шагом (rate_held.rs rule) встречный — хаб:
//! - hubs — якорь, обёртка натива, dex_dex.base_tokens, в этом порядке; только из настроек, чтобы сторона не зависела от момента
//!   подключения. Оба токена — хабы: встречный тот, что раньше;
//! - of — (монета, встречный) для проверки и подключения. Виды, где порядок пары — роль (PMM с ценой оракула, universe_pmm.rs), не
//!   трогаются; остальные проверки сортируют пару сами или спрашивают фабрику о ней в любом порядке;
//! - flipped — у подключаемого пула сторона сменилась: «покупка» и «продажа» в прежних итогах поменялись бы местами, поэтому отметка
//!   сверенных сторон, слот глубины и итоги проверок в памяти стираются, запись недостоверна до нового чтения. На диске монета — часть
//!   тождества факта (check/facts_disk.rs), чужой не берётся;
//! - say — шаг задан, а чего-то не хватает: причина в журнал.
//!
//! Кто вызывает: pools/{universe_attach, universe}.rs, check/source_uni.rs.
//! От чего зависит: tokens_universe.rs, pools/{rate_held, universe_pmm, discover, registry, depth_book}.rs, check/state.rs.
//! Настройки: dex.settlement_contract (якорь), dex.native_wrapped, dex_dex.base_tokens [площадка DEX].

use alloy_primitives::Address;

use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::super::tokens_universe::anchor;
use super::discover::Found;
use super::families::Family;
use super::universe::KIND;
use super::{rate_held, universe_pmm};

/// Хабы по порядку (см. шапку). None — курс с шагом не работает. Ошибок нет.
pub fn hubs(ctx: &Ctx) -> Option<Vec<Address>> {
    rate_held::rule(ctx)?;
    let base = ctx.settings.addresses("dex_dex.base_tokens", ctx.at()).unwrap_or_default();
    let mut out = vec![anchor(ctx).first()?.contract?];
    for a in ctx.addr("dex.native_wrapped").ok().into_iter().chain(base) {
        if !out.contains(&a) {
            out.push(a);
        }
    }
    Some(out)
}

/// (монета, встречный) пары строки вселенной (см. шапку). Ошибок нет.
pub fn of(ctx: &Ctx, family: &Family, (a, b): (Address, Address)) -> (Address, Address) {
    let Some(hubs) = hubs(ctx).filter(|_| !universe_pmm::handles(family)) else {
        return (a, b);
    };
    let place = |t: Address| hubs.iter().position(|h| *h == t).unwrap_or(usize::MAX);
    if place(a) < place(b) { (b, a) } else { (a, b) }
}

/// Сторона подключаемых пулов сменилась — прежние итоги долой (см. шапку). Ошибок нет.
pub fn flipped(u: &Universe, found: &[Found]) {
    for f in found {
        let r = &f.reference;
        if u.reg.is_peer(r) || u.reg.entry(r).is_none_or(|e| e.coin == f.coin) {
            continue;
        }
        u.reg.update(r, |e| e.valid = false);
        u.reg.verified().set(r, 0);
        u.reg.depth().lock().remove(r);
        u.checks.update_pool(r, |facts| *facts = Default::default());
    }
}

/// Почему курс с шагом не работает — в журнал, если причина новая (`said`). Ошибок нет.
pub async fn say(ctx: &Ctx, said: &mut Option<&'static str>) {
    let now = rate_held::missing(ctx);
    if let Some(name) = now.filter(|_| now != *said) {
        let msg = format!("вселенная DEX ↔ DEX: {} задана, но не хватает {name} — курс с шагом не работает, всё по-прежнему", rate_held::STEP);
        ctx.log(Level::Warn, KIND, msg, None).await;
    }
    *said = now;
}
