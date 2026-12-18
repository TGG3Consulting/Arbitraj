//! Файл: venues/bsc_dex/pools/universe_special.rs
//! Что делает: решение 563 (этап 2в DEX ↔ DEX, 4.1.1 проекта) — пулы вселенной из событий создания ОСОБЫХ видов
//! (токенов нет в индексированных полях события, пул многотокенный или пары строит свой справочник): разбор — ТЕМИ ЖЕ
//! функциями рынка (created_log.rs one), но без условия «монета подписки × встречный токен» (любая пара, С3):
//! - Balancer V3 — PoolRegistered хранилища: токены из tokenConfig, все пары (universe_pairs.rs);
//! - Balancer V1 — LOG_NEW_POOL фабрики: токены пула чтением (balancer_v1::load, как у рынка), все пары;
//! - Curve crypto (twocrypto-ng, tricrypto-ng, crypto v1 — created_crypto::candidates), EulerSwap, Carbon, Stabull,
//!   LLAMMA, Yield Basis — функция рынка «событие → кандидаты при встречном токене» вызывается с каждым адресом из
//!   события как встречным (слова лога: индексированные поля и 32-байтовые слова данных с нулевыми старшими 12 байтами)
//!   и со всеми адресами события как «монетами»: получаются все пары токенов пула, а не только пары с USDT;
//! - Bancor V3, Bancor 2.1 (legacy), Uniswap V1 — пары строит справочник вида (пул-ключ пары, не адрес пула): встречный —
//!   хабы вселенной (якорь вселенной и dex.native_wrapped), монеты — адреса события и хабы.
//!
//! Этап 2г: PancakeSwap/Lista StableSwap (NewStableSwapPair) и Ring (пары обёрток) — universe_extra.rs.
//! Кандидат с ключом пула не-адресом (Bancor «a/b», PoolId) — UniPool.cand (проверка — тем ключом). Пары одного пула
//! больше одной — UniPool.multi (ключ с парой).
//! Кто вызывает: pools/universe_tail.rs (resolve — хвост и наблюдатель новых пулов).
//! От чего зависит: ctx.rs, pools/{balancer_v1, bancor_v3, bancor_directory, bancor_legacy, bancor_legacy_directory,
//! created_crypto, euler_swap, carbon_directory, stabull, llamma_directory, yield_basis_directory, uniswap_v1,
//! abi_balancer_v3_kinds, nami, universe_pairs, universe_store}.rs.
//! Настройки: через вызываемые (как у рынка): dex.native_wrapped [bsc_dex], dex.bancor_native_token [DEX] и др.

use std::collections::HashMap;

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, B256};

use super::super::ctx::Ctx;
use super::discover::sorted;
use super::families::{Family, Proto};
use super::family_variant::Variant;
use super::universe_store::{SRC_TAIL, UniPool};
use super::verify::Candidate;

/// Вид разбирается этим модулем (см. шапку). Ошибок нет.
pub fn handles(f: &Family) -> bool {
    let v = f.variant;
    super::universe_extra::handles(f)
        || f.proto == Proto::BalancerV3
        || f.proto.is_curve_crypto()
        || v.euler()
        || v.llamma()
        || matches!(
            v,
            Variant::BalancerV1
                | Variant::BancorLegacy
                | Variant::BancorV3
                | Variant::UniswapV1
                | Variant::YieldBasis
                | Variant::Stabull
                | Variant::Carbon
        )
}

/// Адреса из лога: индексированные поля и слова данных с нулевыми старшими 12 байтами (без нуля, без повторов).
/// Ошибок нет.
pub fn words(log: &Log) -> Vec<Address> {
    let data = log.inner.data.data.as_ref();
    let mut out: Vec<Address> = log.topics().iter().skip(1).map(|t| Address::from_word(*t)).collect();
    for w in data.chunks_exact(32) {
        if w[..12].iter().all(|b| *b == 0) {
            out.push(Address::from_word(B256::from_slice(w)));
        }
    }
    out.retain(|a| !a.is_zero());
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| seen.insert(*a));
    out
}

/// Пулы вселенной из кандидатов рынка: адрес пула — строка кандидата, иначе (ключ пары, PoolId) — UniPool.cand и первый
/// адрес строки; пар одного пула больше одной — multi. Ошибок нет.
pub fn from_candidates(cands: &[Candidate], block: u64) -> Vec<UniPool> {
    let mut out: Vec<UniPool> = Vec::new();
    for c in cands {
        let (t0, t1) = sorted(c.coin, c.quote);
        let (address, cand) = match c.pool.parse::<Address>() {
            Ok(a) => (a, None),
            Err(_) => (c.pool.get(..42).and_then(|s| s.parse().ok()).unwrap_or_default(), Some(c.pool.clone())),
        };
        let p = UniPool {
            family: c.family.id.to_string(),
            address,
            token0: t0,
            token1: t1,
            source: SRC_TAIL.into(),
            block,
            live: true,
            id: None,
            multi: false,
            cand,
        };
        if !out.iter().any(|x| x.family == p.family && x.address == p.address && x.cand == p.cand && x.token0 == t0 && x.token1 == t1) {
            out.push(p);
        }
    }
    let same = |a: &UniPool, b: &UniPool| a.family == b.family && a.address == b.address && a.cand == b.cand;
    let multi: Vec<bool> = out.iter().map(|p| out.iter().filter(|x| same(x, p)).count() > 1).collect();
    for (p, m) in out.iter_mut().zip(multi) {
        p.multi = m;
    }
    out
}

/// Пулы события особого вида (см. шапку). Принимает: окружение служб, хабы (якорь и обёртка натива), вид, лог.
/// Возвращает: пулы (лог не по ABI, нет ответа узла — пусто: событие придёт заново только у наблюдателя, хвост его уже
/// прошёл — пул найдёт следующий проход перечисления или импорт). Ошибок нет.
pub async fn resolve(ctx: &Ctx, hubs: &[Address], f: &'static Family, log: &Log) -> Vec<UniPool> {
    if super::universe_extra::handles(f) {
        return Box::pin(super::universe_extra::resolve(ctx, f, log)).await;
    }
    let block = log.block_number.unwrap_or_default();
    let data = &log.inner.data;
    let w = words(log);
    let coins: HashMap<Address, String> = w.iter().chain(hubs).map(|a| (*a, format!("{a:#x}"))).collect();
    let v = f.variant;
    if f.proto == Proto::BalancerV3 {
        use super::abi_balancer_v3_kinds::IBalancerV3VaultEvents::PoolRegistered;
        let Ok(e) = PoolRegistered::decode_log_data(data) else { return Vec::new() };
        let t: Vec<Address> = e.tokenConfig.iter().map(|x| x.token).collect();
        return super::universe_pairs::of(f.id, e.pool, &t, SRC_TAIL, block);
    }
    if v == Variant::BalancerV1 {
        let Ok(e) = super::balancer_v1::IBPool::LOG_NEW_POOL::decode_log_data(data) else { return Vec::new() };
        let Ok(at) = super::nami::block(ctx, "latest").await else { return Vec::new() };
        let Ok(s) = Box::pin(super::balancer_v1::load(ctx, f, e.pool, &at)).await else { return Vec::new() };
        let t: Vec<Address> = s.assets.iter().map(|a| a.token).collect();
        return super::universe_pairs::of(f.id, e.pool, &t, SRC_TAIL, block);
    }
    if matches!(v, Variant::BancorLegacy | Variant::BancorV3 | Variant::UniswapV1) {
        return from_candidates(&Box::pin(virtual_pairs(ctx, hubs, f, log, &coins)).await, block);
    }
    let mut cands: Vec<Candidate> = Vec::new();
    for q in &w {
        let q = *q;
        let got: Vec<Candidate> = if f.proto.is_curve_crypto() {
            super::created_crypto::candidates(ctx, f, log, q).await.unwrap_or_default()
        } else if v.euler() {
            super::euler_swap::created(f, log, q).ok().flatten().into_iter().collect()
        } else if v == Variant::Carbon {
            super::carbon_directory::created(ctx, f, log, q).ok().flatten().into_iter().collect()
        } else if v == Variant::Stabull {
            super::stabull::created(ctx, f, log, q).await.ok().flatten().into_iter().collect()
        } else if v.llamma() {
            Box::pin(super::llamma_directory::created(ctx, f, log, q)).await.ok().flatten().into_iter().collect()
        } else if v == Variant::YieldBasis {
            Box::pin(super::yield_basis_directory::created(ctx, f, log, q)).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        cands.extend(got);
    }
    from_candidates(&cands, block)
}

/// Пары видов со справочником пар (Bancor V3, Bancor 2.1, Uniswap V1): встречный — каждый хаб. Ошибок нет (сбой
/// чтения — пусто).
async fn virtual_pairs(ctx: &Ctx, hubs: &[Address], f: &'static Family, log: &Log, coins: &HashMap<Address, String>) -> Vec<Candidate> {
    let data = &log.inner.data;
    let mut out = Vec::new();
    match f.variant {
        Variant::BancorLegacy => {
            let Ok(e) = super::bancor_legacy::ILegacy::LiquidityPoolAdded::decode_log_data(data) else { return out };
            let got = super::bancor_legacy_directory::created(ctx, f, e.liquidityPool, coins, hubs);
            out.extend(Box::pin(got).await.unwrap_or_default());
        }
        Variant::BancorV3 => {
            let Ok(e) = super::bancor_v3::IBancor::PoolAdded::decode_log_data(data) else { return out };
            for q in hubs {
                let got = super::bancor_directory::created(ctx, f, e.pool, coins.keys().copied(), *q);
                out.extend(got.unwrap_or_default());
            }
        }
        Variant::UniswapV1 => {
            let Ok(e) = super::uniswap_v1::IFactory::NewExchange::decode_log_data(data) else { return out };
            let Ok(wrapped) = ctx.addr("dex.native_wrapped") else { return out };
            for q in hubs {
                let k = coins.keys().copied();
                out.extend(super::uniswap_v1::created(f, log.inner.address, e.token, e.exchange, wrapped, *q, k));
            }
        }
        _ => {}
    }
    out
}
