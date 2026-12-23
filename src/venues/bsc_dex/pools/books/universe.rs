//! Файл: venues/bsc_dex/pools/books/universe.rs
//! Что делает: решение 585 ч. 4 (группа 1, design-newfam.md §4; этап 2г DEX ↔ DEX) — книги ончейн во вселенной:
//! - Clober V1 — события создания рынка фабрикой dex.factory (CreateVolatileMarket / CreateStableMarket,
//!   CloberMarketFactory.sol) — источники хвоста вселенной (universe_tail.rs sources / one);
//! - Lighter V1 — событие OrderBookCreated фабрики dex.factory (IFactory.sol) — тоже хвост;
//! - Mangrove — открытые рынки читателя dex.quoter (MgvReader.openMarkets(false)) — волна 3 (universe_more.rs);
//!   у пары с несколькими tickSpacing строка одна (чтение книги откажет с причиной — pools/books/mangrove.rs).
//!
//! Строки — с ключом рынка (cand = адрес рынка / ядра): проверка и подключение — без предотбора резервов
//! (universe_state.rs Direct), книга читается целиком (pools/books/load.rs).
//! Кто вызывает: pools/universe_tail.rs (sources, parse), pools/universe_more.rs (find).
//! От чего зависит: pools/{clober_v1, lighter_v1, mangrove, families, universe_store, universe_tail}.rs.
//! Настройки: dex.factory, dex.quoter [DEX].
use alloy::rpc::types::Log;
use alloy_primitives::Address;

use crate::gateway::errors::GatewayResult;

use super::super::super::ctx::Ctx;
use super::super::families::{self, Family};
use super::super::family_variant::Variant;
use super::super::universe_store::{SRC_ENUM, SRC_TAIL, UniPool};
use super::super::universe_tail::Source;

/// Строка вселенной рынка книги. Ошибок нет.
fn row(f: &Family, market: Address, (a, b): (Address, Address), source: &str, block: u64, multi: bool) -> UniPool {
    let (token0, token1) = super::super::discover::sorted(a, b);
    UniPool {
        family: f.id.to_string(),
        address: market,
        token0,
        token1,
        source: source.into(),
        block,
        live: true,
        id: None,
        multi,
        cand: Some(format!("{market:#x}")),
    }
}

/// Источники хвоста: фабрики подключённых Clober V1 и Lighter V1 (DEX без фабрики — пропуск). Ошибок нет.
pub fn sources(ctx: &Ctx) -> Vec<Source> {
    let mut out = Vec::new();
    for f in families::all(ctx).into_iter().filter(|f| families::classify(ctx, f.id).is_ok()) {
        let Ok(address) = ctx.dex_addr("dex.factory", f.id) else { continue };
        let topics = match f.variant {
            Variant::CloberV1 => super::clober_v1::created_topics().to_vec(),
            Variant::LighterV1 => vec![super::lighter_v1::created_topic()],
            _ => continue,
        };
        out.extend(topics.into_iter().map(|topic| Source { address, topic, v4: false, family: f }));
    }
    out
}

/// Строка из лога создания рынка вида `f`. Пусто — не этот лог. Ошибок нет.
pub fn parse(f: &Family, log: &Log, block: u64) -> Vec<UniPool> {
    let got = match f.variant {
        Variant::CloberV1 => super::clober_v1::created(log),
        Variant::LighterV1 => super::lighter_v1::created(log),
        _ => None,
    };
    got.filter(|(m, a, b)| !m.is_zero() && a != b).map_or_else(Vec::new, |(m, a, b)| vec![row(f, m, (a, b), SRC_TAIL, block, false)])
}

/// Вид разбирается волной 3 этого модуля (Mangrove). Ошибок нет.
pub fn handles(f: &Family) -> bool {
    f.variant == Variant::Mangrove
}

/// Волна 3: открытые рынки Mangrove (ядро — dex.factory, читатель — dex.quoter). Принимает: окружение, вид, блок.
/// Возвращает: строки пар. Ошибки: NotConfigured, узел.
pub async fn find(ctx: &Ctx, f: &'static Family, block: u64) -> GatewayResult<Vec<UniPool>> {
    let core = ctx.dex_addr("dex.factory", f.id)?;
    let reader = ctx.dex_addr("dex.quoter", f.id)?;
    let at = super::super::nami::block(ctx, "latest").await?;
    let mut rows: Vec<UniPool> = super::mangrove::markets(ctx, reader, &at)
        .await?
        .into_iter()
        .filter(|(a, b, _)| a != b)
        .map(|(a, b, _)| row(f, core, (a, b), SRC_ENUM, block, true))
        .collect();
    rows.sort_by_key(|r| (r.token0, r.token1));
    rows.dedup_by_key(|r| (r.token0, r.token1));
    Ok(rows)
}
