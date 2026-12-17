//! Файл: venues/bsc_dex/pools/universe_ring.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, 4.1.1 проекта) — пулы Ring (ring_few_v2) во вселенной. Пара фабрики Ring
//! торгует Few-обёртками (fwA/fwB), а рынок и проверка (ring_proof.rs) ведут пару по ИСХОДНЫМ монетам: кандидат —
//! (монета, встречный) исходные, пул — адрес пары (created_log.rs ветка RingFew: обёртка = Layout::wrapped(монета)).
//! Поэтому пары, найденные перечислением allPairs (universe_waves.rs, волна 2) и событием PairCreated фабрики (хвост,
//! universe_special.rs), переводятся на исходные монеты: token() каждой обёртки (FewWrappedToken, тот же вызов, что у
//! ring_proof.rs IRingProof::token), и обёртка принимается, только если Layout::wrapped(исходная) = эта обёртка
//! (CREATE2 FewFactory — та же функция, что у рынка). Не подтвердилось — пара пропускается.
//! Предотбор по балансам к исходным монетам неприменим (на паре лежат обёртки) — пул идёт без предотбора
//! (UniPool.cand = адрес пары → universe_state.rs Direct); проверка и подключение — как у рынка (ring_proof.rs).
//! Кто вызывает: pools/universe_waves.rs (волна 2), pools/universe_extra.rs (хвост).
//! От чего зависит: ctx.rs, pools/{ring, families, universe_enum, universe_store}.rs.
//! Настройки: через ring::active — dex.factory, dex.few_factory, dex.few_init_hash и др. [DEX ring_few_v2].
//!
//! Ring: https://ringprotocol.gitbook.io/ring/docs/deployments (FewWrappedToken.token(), FewFactory).

use std::collections::{BTreeMap, BTreeSet};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes};

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::families;
use super::family_variant::Variant;
use super::ring::Layout;
use super::universe_enum::{Answer, chunked};
use super::universe_store::UniPool;

alloy::sol! {
    interface IUniFew {
        function token() external view returns (address);
    }
}

/// Строки вида Ring (по id DEX). Ошибок нет.
pub fn is_ring(ctx: &Ctx, family: &str) -> bool {
    families::classify(ctx, family).is_ok_and(|f| f.variant == Variant::RingFew)
}

/// Перевод пар обёрток на исходные монеты (чистая функция): `under` — ответ token() по каждой обёртке. Пара, у которой
/// хотя бы одна обёртка не подтверждена Layout::wrapped, пропускается. Ошибок нет.
pub fn map(layout: &Layout, rows: Vec<UniPool>, under: &BTreeMap<Address, Address>) -> Vec<UniPool> {
    let real = |fw: Address| under.get(&fw).copied().filter(|u| !u.is_zero() && layout.wrapped(*u) == fw);
    rows.into_iter()
        .filter_map(|mut p| {
            let (a, b) = (real(p.token0)?, real(p.token1)?);
            let (t0, t1) = super::discover::sorted(a, b);
            p.token0 = t0;
            p.token1 = t1;
            p.cand = Some(format!("{:#x}", p.address));
            Some(p)
        })
        .collect()
}

/// Ответы token() → карта «обёртка → исходная» (чистая функция; не по ABI — пропуск). Ошибок нет.
pub fn answers(fw: &[Address], got: &[Answer]) -> BTreeMap<Address, Address> {
    fw.iter()
        .zip(got)
        .filter_map(|(w, a)| Some((*w, IUniFew::tokenCall::abi_decode_returns(a.as_ref().ok()?).ok()?)))
        .collect()
}

/// Пары Ring из `rows` (прочие виды — как есть): token() обёрток пачками Multicall3 очереди служб, затем map.
/// Принимает: окружение служб, (Multicall3, пачка), id DEX строк, строки. Ошибки: узел; профиль Ring не задан — строки
/// Ring пропускаются (как у рынка: classify не подключает Ring без профиля).
pub async fn fix(ctx: &Ctx, (mc, batch): (Address, usize), family: &str, rows: Vec<UniPool>) -> GatewayResult<Vec<UniPool>> {
    if rows.is_empty() || !is_ring(ctx, family) {
        return Ok(rows);
    }
    let Ok(layout) = super::ring::active(ctx, family) else {
        return Ok(Vec::new());
    };
    let fw: Vec<Address> = rows.iter().flat_map(|p| [p.token0, p.token1]).collect::<BTreeSet<_>>().into_iter().collect();
    let calls: Vec<(Address, Bytes)> = fw.iter().map(|w| (*w, Bytes::from(IUniFew::tokenCall {}.abi_encode()))).collect();
    let got = chunked(ctx, mc, batch, &calls).await?;
    Ok(map(&layout, rows, &answers(&fw, &got)))
}
