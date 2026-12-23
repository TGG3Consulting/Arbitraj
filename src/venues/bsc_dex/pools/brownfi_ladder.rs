//! Файл: venues/bsc_dex/pools/brownfi_ladder.rs
//! Что делает: решение 585 ч. 4 (суд: BrownFi — вариант А) — состояние пары BrownFi V2 / V3 на блоке за два обращения к
//! узлу (oracle_read.rs):
//! • постоянное (fixed, до смены своих настроек OWN — решение 612; перед ордером не читается): пара и фабрика проверены (brownfi.rs market), код модуля dex.router =
//!   dex.module_runtime_hashes, оракул фабрики, контракт Pyth, ленты токенов, слоты баланса токенов (подмена входа);
//! • каждой пачкой: пауза фабрики, minPriceAge() (предел возраста, им пара зовёт цену), те же оракул, Pyth и ленты,
//!   publishTime лент (IPyth.getPriceUnsafe — pyth-sdk-solidity IPyth.sol / PythStructs.sol). Сменились — StaleData,
//!   постоянное читается заново. Запас = publishTime + предел − время блока, решение — oracle_fresh::judge;
//! • лента не заведена у Pyth (откат PriceFeedNotFound, проверка — в fixed): пул загружен без лесенки с причиной
//!   «лента не заведена» (oracle_fresh::no_feed), каждым блоком узел не спрашивается; заново — через
//!   tax.recheck_interval_s или при смене своих настроек;
//! • точка лесенки — BrownFiModule.quote (quote/oracle_module.rs): view-квотера у пары нет (swap задаёт выход), модуль
//!   бинпоиском (dex.oracle_amm_search_steps проб, каждая — настоящий swap с откатом) находит наибольший выход под точный
//!   вход; тот же бинпоиск — при исполнении.
//!
//! Кто вызывает: pools/oracle_fresh.rs load. От чего зависит: brownfi.rs, oracle_read.rs, oracle_fresh.rs,
//! direct_module.rs, market_rule.rs, books/before_order.rs, exec/presell_slot{,_find}.rs.
//! Настройки: OWN, dex.oracle_amm_search_steps, dex.oracle_fresh_margin_s, dex.pmm_ladder_usd [DEX];
//! presell.balance_slot_scan [площадка DEX]; tax.recheck_interval_s.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use alloy::sol_types::SolError;
use alloy_primitives::{Address, B256, U256, hex};
use serde_json::{Value, json};

use super::super::ctx::Ctx;
use super::super::exec::{presell_slot, presell_slot_find};
use super::super::node::rpc;
use super::super::tokens::Tokens;
use super::books::before_order;
use super::brownfi::{self, IBrownFi};
use super::families::Family;
use super::market_rule::{self, Memory, Own};
use super::nami_batch as batch;
use super::oracle_fresh::{Feed, judge, no_feed};
use super::oracle_read::Market;
use super::registry::Registry;
use crate::core::types::PoolState;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::settings::read::At;

alloy::sol! {
    /// Pyth: pyth-sdk-solidity IPyth.getPriceUnsafe → PythStructs.Price.
    interface IPyth {
        struct Price { int64 price; uint64 conf; int32 expo; uint256 publishTime; }
        function getPriceUnsafe(bytes32 id) external view returns (Price memory price);
        error PriceFeedNotFound();
    }
}

/// Ключ постоянного: площадка, id DEX, пара.
type Key = (&'static str, &'static str, Address);

/// Постоянное проверенной пары (см. шапку).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Fixed {
    oracle: Address,
    pyth: Address,
    feeds: [B256; 2],
}

static FIXED: LazyLock<Memory<Key, Fixed>> = LazyLock::new(Memory::new);
/// Не заведённая лента пары: лента, когда проверено.
static NO_FEED: LazyLock<Memory<Key, (B256, Instant)>> = LazyLock::new(Memory::new);
/// Настройки DEX, от которых зависит постоянное: brownfi.rs market и direct_module.rs verify_code. Площадки — перебор слота.
const OWN: [&str; 5] = ["dex.kind", "dex.factory", "dex.factory_runtime_hash", "dex.router", "dex.module_runtime_hashes"];

/// Лента, которой у оракула нет, если проверена на этих настройках и tax.recheck_interval_s не прошёл (не задан —
/// до смены своих настроек). Ошибок нет.
fn missing(ctx: &Ctx, key: &Key, now: &Own) -> Option<B256> {
    let (feed, at) = NO_FEED.get(key, now)?;
    let pause = ctx.settings.integer("tax.recheck_interval_s", At::default()).ok().map(Duration::from_secs);
    pause.is_none_or(|p| at.elapsed() < p).then_some(feed)
}

/// Первая из лент, на которую Pyth отвечает PriceFeedNotFound. Ошибки: узел, иной откат.
async fn absent(at: &Value, ctx: &Ctx, pyth: Address, feeds: [B256; 2]) -> GatewayResult<Option<B256>> {
    for id in feeds {
        let (method, params) = batch::view(at, pyth, IPyth::getPriceUnsafeCall { id });
        // Одиночный вызов: селектор отката — в сыром ответе этого вызова, а не всей пачки.
        if let Err(e) = rpc::call::<Value>(ctx, method, params).await {
            let selector = hex::encode(IPyth::PriceFeedNotFound::SELECTOR);
            if e.code == ErrorCode::SwapReverted && e.raw.as_deref().is_some_and(|r| r.contains(&selector)) {
                return Ok(Some(id));
            }
            return Err(e);
        }
    }
    Ok(None)
}

/// Постоянное пары: из памяти или полной проверкой. Ошибки: пара или модуль не подтверждены, узел; NotConfigured —
/// presell.balance_slot_scan не задана; NoRoute — слот баланса токена не найден или перед ордером постоянного нет в памяти. Err внутри — лента не заведена.
async fn fixed(ctx: &Ctx, m: &Market<'_>, key: Key, factory: Address, block: u64) -> GatewayResult<Result<Fixed, B256>> {
    let own = || market_rule::own(ctx, m.f.id, &OWN, &[presell_slot::SETTING]);
    let now = own();
    if let Some(x) = FIXED.get(&key, &now) {
        return Ok(Ok(x));
    }
    if let Some(feed) = missing(ctx, &key, &now) {
        return Ok(Err(feed));
    }
    before_order::constant(ctx, m.f.id)?;
    let at = super::nami::block(ctx, &m.tag).await?;
    let module = ctx.dex_addr("dex.router", m.f.id)?;
    tokio::try_join!(brownfi::market(ctx, m.f, m.pool, m.tokens, &at), super::direct_module::verify_code(ctx, m.f.id, module, &at))?;
    let orc = IBrownFi::priceOracleCall {};
    let (a, b) = (IBrownFi::priceFeedIdsCall { token: m.tokens.0 }, IBrownFi::priceFeedIdsCall { token: m.tokens.1 });
    let calls = [batch::view(&at, factory, orc.clone()), batch::view(&at, factory, a.clone()), batch::view(&at, factory, b.clone())];
    let [o, x, y] = batch::read(ctx, calls).await?;
    let oracle = batch::decode(&o, orc)?;
    let py = IBrownFi::pythContractCall {};
    let [p] = batch::read(ctx, [batch::view(&at, oracle, py.clone())]).await?;
    let (pyth, feeds) = (batch::decode(&p, py)?, [batch::decode(&x, a)?, batch::decode(&y, b)?]);
    if let Some(feed) = absent(&at, ctx, pyth, feeds).await? {
        NO_FEED.put(ctx, key, (now, own()), (feed, Instant::now()))?;
        return Ok(Err(feed));
    }
    let n = presell_slot::scan(ctx)?.ok_or_else(|| {
        ctx.not_set(presell_slot::SETTING, "BrownFi: не задана presell.balance_slot_scan (подмена баланса входа)")
    })?;
    for token in [m.tokens.0, m.tokens.1] {
        presell_slot_find::find(ctx, token, module, U256::from(u128::MAX >> 1), block.into(), n)
            .await
            .map_err(|why| ctx.err(ErrorCode::NoRoute, format!("BrownFi: баланс входа не подменить: {why}")))?;
    }
    let got = Fixed { oracle, pyth, feeds };
    FIXED.put(ctx, key, (now, own()), got)?;
    Ok(Ok(got))
}

/// Что делает: состояние пары на блоке (см. шапку). Принимает: окружение, монеты, реестр, вид, пару, токены пары (по
/// возрастанию), встречный токен, блок. Возвращает: OraclePmm (устарела — feasible = false и stale). Ошибки: узел,
/// NotApplicable (пара не подтверждена, пауза), NotConfigured (настройка), StaleData.
#[allow(clippy::too_many_arguments)]
pub(super) async fn load(ctx: &Ctx, tokens: &Tokens, reg: &Registry, f: &Family, pair: Address, pool: (Address, Address),
    counter: Address, block: u64) -> GatewayResult<PoolState> {
    let generation = ctx.settings.generation();
    let m = Market { f, pool: pair, tokens: pool, counter, tag: super::super::node::call::block_tag(block) };
    let (factory, key) = (ctx.dex_addr("dex.factory", f.id)?, (ctx.place.id, f.id, pair));
    let x = match fixed(ctx, &m, key, factory, block).await? {
        Ok(x) => x,
        Err(feed) => return m.finish(ctx, Some(no_feed(format!("{feed:#x}"))), Vec::new(), Vec::new(), generation).await,
    };
    let sizes = m.sizes(ctx, tokens, reg).await?;
    let tag: Value = json!(m.tag);
    let (paused, age, orc, py) = (IBrownFi::isPausedCall {}, IBrownFi::minPriceAgeCall {}, IBrownFi::priceOracleCall {}, IBrownFi::pythContractCall {});
    let ids = [pool.0, pool.1].map(|token| IBrownFi::priceFeedIdsCall { token });
    let prices = x.feeds.map(|id| IPyth::getPriceUnsafeCall { id });
    let facts = vec![
        batch::view(&tag, factory, paused.clone()),
        batch::view(&tag, factory, age.clone()),
        batch::view(&tag, factory, orc.clone()),
        batch::view(&tag, x.oracle, py.clone()),
        batch::view(&tag, factory, ids[0].clone()),
        batch::view(&tag, factory, ids[1].clone()),
        batch::view(&tag, x.pyth, prices[0].clone()),
        batch::view(&tag, x.pyth, prices[1].clone()),
    ];
    let r = m.round(ctx, facts, &sizes.buys).await?;
    if batch::decode(&r.facts[0], paused)? {
        return Err(brownfi::invalid(ctx));
    }
    let [i0, i1] = ids;
    let now = Fixed {
        oracle: batch::decode(&r.facts[2], orc)?,
        pyth: batch::decode(&r.facts[3], py)?,
        feeds: [batch::decode(&r.facts[4], i0)?, batch::decode(&r.facts[5], i1)?],
    };
    if now != x {
        FIXED.forget(&key);
        return Err(ctx.err(ErrorCode::StaleData, "BrownFi: оракул, Pyth или ленты фабрики сменились — пара проверяется заново"));
    }
    let max_age = u64::try_from(batch::decode(&r.facts[1], age)?).map_err(|_| brownfi::invalid(ctx))?;
    let [p0, p1] = prices;
    let times = [batch::decode(&r.facts[6], p0)?.publishTime, batch::decode(&r.facts[7], p1)?.publishTime];
    let ages = x.feeds.into_iter().zip(times).map(|(f, t)| Feed::new(format!("{f:#x}"), t, max_age)).collect();
    let stale = judge(ctx, f.id, ages, r.time)?;
    m.finish(ctx, stale, r.bought, sizes.sells, generation).await
}
