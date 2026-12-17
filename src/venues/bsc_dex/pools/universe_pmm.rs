//! Файл: venues/bsc_dex/pools/universe_pmm.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, 4.1.1 проекта) — пулы общих контрактов с котировкой по оракулу во
//! вселенной. Пул у вида единственный и задан настройкой DEX (dex.pmm_pool) — берётся из настроек сети, как у рынка:
//! - PMM Elfomo / BaiBai / LunarBase — профиль DEX (pmm_profile.rs Profile::read: контракт, встречная монета
//!   dex.pmm_counter, базовые монеты dex.pmm_base_tokens): пары «базовая → встречная» — ровно те, что принимает
//!   проверка рынка (Profile::pair в elfomo.rs / baibai.rs / lunar.rs);
//! - WooFi WooPPV2 — контракт dex.pmm_pool, встречная — его quoteToken() (IWooPPV2.sol L67, abi_woo.rs; та же, что у
//!   woo_quote.rs и verify_woo.rs), базовые — монеты вселенной, у которых оракул dex.oracle даёт цену: state(монета)
//!   (factory_ask.rs Q::Woo — тот же вопрос и разбор, что у поиска рынка factory_calls.rs). Перечисления базовых монет
//!   у WooPPV2 и оракула нет (tokenInfos — mapping), события добавления монеты нет — спрашиваются монеты вселенной
//!   (токены подключённых пулов и хабы) каждым проходом волн.
//!
//! Порядок монет строки — «базовая, встречная» (проверка рынка различает стороны: verify_woo.rs, Profile::pair);
//! ключ — с парой (UniPool.cand = адрес контракта), без предотбора (universe_state.rs Direct: у Elfomo запасы — в
//! хранилище, не на контракте).
//! Кто вызывает: pools/universe_more.rs.
//! От чего зависит: ctx.rs, pools/{pmm_profile, factory_ask, abi_woo, families, universe_enum, universe_store}.rs.
//! Настройки: dex.pmm_pool, dex.pmm_counter, dex.pmm_base_tokens, dex.oracle [DEX] (через Profile::read — и прочие
//! роли профиля); dex.multicall3, dex_dex.universe_batch [bsc_dex].

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes};

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::abi_woo::IWooPP;
use super::factory_ask::{Q, decode_q, encode_q};
use super::families::{Family, Proto};
use super::universe_enum::chunked;
use super::universe_store::{SRC_ENUM, UniPool};

/// Вид — общий контракт этого модуля. Ошибок нет.
pub fn handles(f: &Family) -> bool {
    matches!(f.proto, Proto::Elfomo | Proto::BaiBai | Proto::Lunar | Proto::WooPP)
}

/// Строки «базовая → встречная» контракта `pool` (чистая функция): одна на базовую; пар у контракта больше одной —
/// multi. Ошибок нет.
pub fn rows(family: &str, pool: Address, bases: &[Address], counter: Address, block: u64) -> Vec<UniPool> {
    let list: Vec<Address> = bases.iter().copied().filter(|b| *b != counter && !b.is_zero()).collect();
    let multi = list.len() > 1;
    list.iter()
        .map(|b| UniPool {
            family: family.to_string(),
            address: pool,
            token0: *b,
            token1: counter,
            source: SRC_ENUM.into(),
            block,
            live: true,
            id: None,
            multi,
            cand: Some(format!("{pool:#x}")),
        })
        .collect()
}

/// Проход по виду `f` (см. шапку). Принимает: окружение служб, (Multicall3, пачка), монеты вселенной, блок. Возвращает:
/// строки контракта. Ошибки: профиль не задан или противоречив (NotConfigured / NotApplicable), узел.
pub async fn find(ctx: &Ctx, (mc, batch): (Address, usize), f: &'static Family, coins: &[Address], block: u64) -> GatewayResult<Vec<UniPool>> {
    if f.proto != Proto::WooPP {
        let p = super::pmm_profile::Profile::read(ctx, f.id, f.proto)?;
        return Ok(rows(f.id, p.pool, &p.bases, p.counter, block));
    }
    let pool = ctx.dex_addr("dex.pmm_pool", f.id)?;
    let oracle = ctx.dex_addr("dex.oracle", f.id)?;
    let q = chunked(ctx, mc, batch, &[(pool, Bytes::from(IWooPP::quoteTokenCall {}.abi_encode()))]).await?;
    let Some(quote) = q.first().and_then(|a| IWooPP::quoteTokenCall::abi_decode_returns(a.as_ref().ok()?).ok()) else {
        return Ok(Vec::new());
    };
    let ask = Q::Woo(pool);
    let list: Vec<Address> = coins.iter().copied().filter(|c| *c != quote).collect();
    let calls: Vec<(Address, Bytes)> = list.iter().map(|c| (oracle, encode_q(ask, *c, quote))).collect();
    let got = chunked(ctx, mc, batch, &calls).await?;
    let bases: Vec<Address> = list
        .iter()
        .zip(&got)
        .filter(|(_, a)| a.as_ref().ok().and_then(|b| decode_q(ask, b).ok()).is_some_and(|p| p.contains(&pool)))
        .map(|(c, _)| *c)
        .collect();
    Ok(rows(f.id, pool, &bases, quote, block))
}
