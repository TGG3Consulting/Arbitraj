//! Файл: venues/bsc_dex/pools/universe_ambient.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, 4.1.1 проекта) — пулы Ambient (ambient_ethereum, CrocSwapDex) во
//! вселенной. Пул Ambient — не контракт: рынок (base, quote, poolIdx) внутри одного CrocSwapDex, id = keccak(base,
//! quote, poolIdx) (core/types/ambient.rs Market). События инициализации пула у протокола НЕТ: ColdPath.initPool
//! ничего не эмитит (CrocSwap/CrocSwap-Protocol master contracts/callpaths/ColdPath.sol L82-L127 — userCmd/initPool),
//! и в CrocEvents.sol нет события создания пула (только шаблоны SetPoolTemplate/DisablePoolTemplate по poolIdx) — то же
//! записано у рынка (created_log.rs: «Governed singleton has no general pool-created or swap log»). Поэтому источник —
//! тот же, что у рынка (ambient_directory.rs scan), но без условия «монета подписки × встречный»:
//! 1. ключи официального индексатора GraphCache `pool_list` (dex.ambient_index_url; ambient_directory::index_keys) и
//!    ключи, уже подтверждённые вселенной (своя карта OWN; справочник рынка ctx.index.ambient не читается и не пишется);
//! 2. каждый ключ проверяется на узле тем же queryPoolParams(base, quote, poolIdx) CrocQuery (schema = 1, tickSize ≠ 0 —
//!    рынок инициализирован), пачками dex.load_batch на одном блоке;
//! 3. подтверждённые — в свою карту вселенной (по ней проверка пула ambient_directory::resolve находит рынок, если ключа
//!    нет у рынка — суд С-2г-1 Б1) и пулом
//!    вселенной: синглтон (CrocSwapDex, id), токены — Market::tokens (нативный ETH → dex.native_wrapped), без
//!    предотбора (universe_state.rs Direct: балансы общие у CrocSwapDex).
//!
//! Индексатор недоступен — проверяются сохранённые ключи (как у рынка), причина — в журнал.
//! Кто вызывает: pools/universe_more.rs.
//! От чего зависит: ctx.rs, core/types/ambient.rs, pools/{ambient, ambient_directory, balancer_v1 (individual),
//! load_batch, families, universe_store}.rs, quote/white_state.rs (канонический блок).
//! Настройки: dex.ambient_index_url, dex.evm_chain_id [DEX ambient_ethereum]; dex.native_wrapped, dex.load_batch.

use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, RwLock};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256};

use crate::core::types::ambient::Market;
use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::ambient::{self, ICroc};
use super::families::Family;
use super::universe_store::{SRC_ENUM, UniPool};

/// Ключи рынков, подтверждённые вселенной (суд С-2г-1 Б1): своя карта, рынок её не читает в поиске (ambient_directory
/// scan берёт только свой справочник ctx.index.ambient); проверка и котировка пула (ambient_directory::resolve) спрашивают
/// её последней — только для ключа, которого нет ни в справочнике рынка, ни среди dex.ambient_pool_indices.
type Keys = HashMap<(u64, Address, B256), Market>;
static OWN: LazyLock<RwLock<Keys>> = LazyLock::new(Default::default);

/// Рынок ключа `id` из карты вселенной — только при явном признаке «пул вселенной» `universe` (Ctx::universe, суд
/// С-2г-2); иначе None (пул рынка с ключом лишь в карте вселенной получает отказ). Ошибок нет.
pub(super) fn known(universe: bool, chain: u64, dex: Address, id: B256) -> Option<Market> {
    universe.then(|| OWN.read().unwrap_or_else(|e| e.into_inner()).get(&(chain, dex, id)).copied()).flatten()
}

/// Подтверждённые рынки `ok` CrocSwapDex `dex` — в карту вселенной (прежние ключи этого CrocSwapDex заменяются). Ошибок нет.
fn keep(chain: u64, dex: Address, ok: &[Market]) {
    let mut own = OWN.write().unwrap_or_else(|e| e.into_inner());
    own.retain(|(c, d, _), _| !(*c == chain && *d == dex));
    own.extend(ok.iter().map(|m| ((chain, dex, m.id()), *m)));
}

/// Пулы вселенной подтверждённых рынков (чистая функция). Принимает: id DEX, адрес CrocSwapDex, рынки, обёртку натива,
/// блок. Рынок без пары токенов (Market::tokens — None) пропускается. Ошибок нет.
pub fn rows(family: &str, dex: Address, markets: &[Market], wrapped: Address, block: u64) -> Vec<UniPool> {
    markets
        .iter()
        .filter_map(|m| {
            let [a, b] = m.tokens(wrapped)?;
            let (t0, t1) = super::discover::sorted(a, b);
            Some(UniPool {
                family: family.to_string(),
                address: dex,
                token0: t0,
                token1: t1,
                source: SRC_ENUM.into(),
                block,
                live: true,
                id: Some(m.id()),
                multi: false,
                cand: None,
            })
        })
        .collect()
}

/// Проход по виду `f` (см. шапку). Возвращает: пулы подтверждённых рынков. Ошибки: роли CrocSwapDex не подтверждены,
/// настройки, узел.
pub async fn find(ctx: &Ctx, f: &'static Family) -> GatewayResult<Vec<UniPool>> {
    let tip = super::super::quote::white_state::head(ctx, "latest").await?;
    let block = tip.selector();
    let r = ambient::bind(ctx, f, &block).await?;
    let chain = ctx.chain_id().ok_or_else(|| ambient::bad(ctx))?;
    let wrapped = ctx.addr("dex.native_wrapped")?;
    let mut keys: BTreeSet<(Address, Address, alloy_primitives::U256)> = BTreeSet::new();
    match super::ambient_directory::index_keys(ctx, f, chain).await {
        Ok(v) => keys.extend(v.into_iter().map(|m| (m.base, m.quote, m.index))),
        Err(e) => {
            let msg = format!("вселенная DEX ↔ DEX: {}: индексатор Ambient недоступен ({}) — проверяются сохранённые ключи", f.id, e.message);
            ctx.log(Level::Warn, super::universe::KIND, msg, None).await;
        }
    }
    let saved: Vec<Market> = {
        let own = OWN.read().unwrap_or_else(|e| e.into_inner());
        own.iter().filter(|((c, d, _), _)| *c == chain && *d == r.dex).map(|(_, m)| *m).collect()
    };
    keys.extend(saved.into_iter().map(|m| (m.base, m.quote, m.index)));
    let list: Vec<Market> = keys
        .into_iter()
        .map(|(base, quote, index)| Market { base, quote, index })
        .filter(|m| m.tokens(wrapped).is_some())
        .collect();
    let mut ok = Vec::new();
    for group in list.chunks(super::load_batch::batch(ctx)?.max(1)) {
        let calls: Vec<_> = group.iter().map(|m| ambient::params(r.query, *m)).collect();
        let values = super::balancer_v1::individual(ctx, &calls, &block).await?;
        for (m, v) in group.iter().zip(values) {
            let live = v.ok().and_then(|raw| ICroc::queryPoolParamsCall::abi_decode_returns(&raw).ok());
            if live.is_some_and(|p| p.schema == 1 && p.tickSize != 0) {
                ok.push(*m);
            }
        }
    }
    // Суд С-2г-1 Б1: подтверждённые ключи — в свою карту вселенной, не в справочник процесса рынка (ctx.index.ambient).
    keep(chain, r.dex, &ok);
    Ok(rows(f.id, r.dex, &ok, wrapped, tip.number.to::<u64>()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Суд С-2г-2, на записи ambient_ethereum_index (ключи pool_list GraphCache, first_run_dex_2026-11-26): ключ из карты
    /// вселенной отдаётся только при признаке «пул вселенной»; окружению рынка — None (пул рынка получает отказ).
    #[test]
    fn universe_keys_only_for_universe_callers() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/first_run_dex_2026-11-26/ambient_ethereum_index.json");
        let d: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let m = &d["markets"][0];
        let market = Market {
            base: m[0].as_str().unwrap().parse().unwrap(),
            quote: m[1].as_str().unwrap().parse().unwrap(),
            index: alloy_primitives::U256::from(m[2].as_u64().unwrap()),
        };
        // Пространство ключей — своё у теста (CrocSwapDex — адрес, не встречающийся в записи).
        let (chain, dex) = (u64::from_be_bytes(*b"dexdex2d"), Address::repeat_byte(0x2d));
        keep(chain, dex, &[market]);
        assert_eq!(known(true, chain, dex, market.id()), Some(market), "пул вселенной находит рынок");
        assert_eq!(known(false, chain, dex, market.id()), None, "пул рынка — отказ");
    }

    /// Решение 620 (К26, Н-6): поиск ключа целиком (ambient_directory::resolve) на той же записи с семейством Ambient: ребро
    /// пула рынка от Ctx::universe не зависит; ключ, известный только вселенной, рынку — отказ.
    #[tokio::test]
    async fn market_pool_resolves_the_same_under_either_flag() {
        use super::super::super::hashflow::recovery_tests::{directory, parts};
        use crate::settings::scope::Scope;
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/first_run_dex_2026-11-26/ambient_ethereum_index.json");
        let d: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let [ours, theirs] = [0, 1].map(|i| {
            let m = &d["markets"][i];
            let a = |k: usize| m[k].as_str().unwrap().parse::<Address>().unwrap();
            Market { base: a(0), quote: a(1), index: alloy_primitives::U256::from(m[2].as_u64().unwrap()) }
        });
        let mut ctx = parts(&directory("ambient-flag", 1), 1, Address::ZERO).await.ctx.clone();
        let wrapped: Address = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2".parse().unwrap();
        let own = Scope::Venue(ctx.place.id.into());
        for (k, v) in [("dex.evm_chain_id", serde_json::json!(1)), ("dex.native_wrapped", serde_json::json!(wrapped))] {
            ctx.settings.set(k, own.clone(), Some(v), "тест").await.unwrap();
        }
        let f = super::super::families::make("ambient-flag-test", "ambient_ethereum").unwrap();
        let dex = Address::repeat_byte(0x2e);
        ctx.index.with(|s| s.ambient.insert((1, dex, ours.id()), ours));
        keep(1, dex, &[ours, theirs]);
        let seen = |ctx: &Ctx, m: Market| {
            let [a, b] = m.tokens(wrapped).unwrap();
            super::super::ambient_directory::resolve(ctx, f, dex, m.id(), (a, b)).ok()
        };
        ctx.universe = false;
        assert_eq!((seen(&ctx, ours), seen(&ctx, theirs)), (Some(ours), None), "рынок");
        ctx.universe = true;
        assert_eq!((seen(&ctx, ours), seen(&ctx, theirs)), (Some(ours), Some(theirs)), "вселенная");
    }
}
