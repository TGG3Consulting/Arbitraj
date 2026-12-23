//! Файл: venues/bsc_dex/pools/oracle_fresh.rs
//! Что делает: решение 585 ч. 4 (проект newfam §5, ответ владельца А — торгуем только при свежей цене на цепи, Hermes
//! не делаем) — свежесть цены оракула пула на блоке чтения у оракульных AMM (Nabla, BrownFi V2/V3):
//! • check — BrownFi, на том же блоке: время цены лент Pyth (publishTime из IPyth.getPriceUnsafe — pyth-sdk-solidity
//!   IPyth.sol / PythStructs.sol), предел — factory.minPriceAge(); у Nabla ленты Chainlink — nabla_fresh.rs;
//! • judge — запас ленты = время цены + предел возраста ИЗ КОНТРАКТА − время блока. Запас < dex.oracle_fresh_margin_s
//!   или настройка не задана — Some(OracleStale): вызывающий ставит feasible = false (пул не котируется), причина — в
//!   состоянии пула;
//! • why — своя причина кандидата и предпроверки (quote/select.rs, exec/precheck.rs) до общей «пустой пул» (Р1);
//! • watch — событие журнала и уведомления dex.oracle_stale на переходе «свежая → устарела» и обратно (правило Н4
//!   pool_fail_note.rs: на смену кода, не текста; повтор того же состояния не пишется).
//! Кто вызывает: pools/brownfi.rs (check), pools/nabla_fresh.rs (judge), pools/{brownfi_ladder, nabla}.rs (header), pools/reload.rs put_new (watch),
//! quote/select.rs и exec/precheck.rs (why).
//! От чего зависит: core/types (OracleStale, PoolState), nami_batch.rs, node/rpc.rs, listen.rs (Pools: out), журнал.
//! Настройки: dex.oracle_fresh_margin_s [DEX].

use alloy_primitives::{Address, B256, U64, U256};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::core::types::{OracleStale, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::depth_book::label;
use super::listen::Pools;
use super::nami_batch as batch;
use super::registry::Entry;

alloy::sol! {
    /// Pyth: pyth-sdk-solidity IPyth.getPriceUnsafe → PythStructs.Price.
    interface IPyth {
        struct Price { int64 price; uint64 conf; int32 expo; uint256 publishTime; }
        function getPriceUnsafe(bytes32 id) external view returns (Price memory price);
    }
}

/// Настройка запаса свежести (секунды).
pub const MARGIN: &str = "dex.oracle_fresh_margin_s";
/// Код события уведомлений «цена оракула пула устарела / снова свежая» (notify/catalog.rs).
pub const CODE: &str = "dex.oracle_stale";

/// Что делает: состояние пары оракульного AMM на блоке (load.rs state, решение 585 ч. 4): BrownFi —
/// brownfi_ladder.rs, Nabla — nabla.rs. Принимает: как load.rs state. Ошибки: как у загрузчиков.
#[allow(clippy::too_many_arguments)]
pub(super) async fn load(ctx: &Ctx, tokens: &super::super::tokens::Tokens, reg: &super::registry::Registry, f: &super::families::Family,
    pool: Address, pair: (Address, Address), counter: Address, block: u64) -> GatewayResult<super::load::Loaded> {
    let state = if f.variant.brownfi() {
        Box::pin(super::brownfi_ladder::load(ctx, tokens, reg, f, pool, pair, counter, block)).await?
    } else {
        Box::pin(super::nabla::load(ctx, tokens, reg, f, pool, pair, counter, block)).await?
    };
    Ok(super::load::Loaded { state, ticks: None, bins: None, fee_pips: None })
}

/// Что делает: настройки, без которых вид оракульного AMM не подключается (families.rs required). Ошибок нет.
pub fn required(v: super::family_variant::Variant) -> Vec<&'static str> {
    let mut l = vec!["dex.factory", "dex.factory_runtime_hash", "dex.pmm_ladder_usd", MARGIN, "dex.router", "dex.module_runtime_hashes"];
    if v == super::family_variant::Variant::Nabla { l.extend(["dex.pmm_pool", "dex.oracle"]) } else { l.push(super::brownfi_ladder::STEPS) }
    l
}

/// Что делает: заголовок блока — канонический селектор для eth_call (хеш, как nami::block) и время блока. Принимает:
/// окружение, тег блока. Возвращает: (селектор, время, с). Ошибки: узел; BadResponse — время не число.
pub async fn header(ctx: &Ctx, tag: &str) -> GatewayResult<(Value, u64)> {
    #[derive(Deserialize)]
    struct Header {
        hash: B256,
        timestamp: U64,
    }
    let h: Header = rpc::call(ctx, "eth_getBlockByNumber", json!([tag, false])).await?;
    let at = json!({"blockHash": h.hash, "requireCanonical": true});
    Ok((at, h.timestamp.to::<u64>()))
}

/// Что делает: свежесть лент Pyth на блоке (см. шапку). Принимает: окружение, id DEX, адрес контракта Pyth (из оракула
/// пула), ленты, предел возраста из контракта, селектор и время блока. Возвращает: None — запас каждой ленты не
/// меньше настройки; Some — худшая лента. Ошибки: узел, ответ не по ABI.
#[allow(clippy::too_many_arguments)]
pub async fn check(
    ctx: &Ctx,
    id: &str,
    pyth: Address,
    feeds: [B256; 2],
    max_age_s: u64,
    at: &Value,
    block_time: u64,
) -> GatewayResult<Option<OracleStale>> {
    let (a, b) = (IPyth::getPriceUnsafeCall { id: feeds[0] }, IPyth::getPriceUnsafeCall { id: feeds[1] });
    let [ra, rb] = batch::read(ctx, [batch::view(at, pyth, a.clone()), batch::view(at, pyth, b.clone())]).await?;
    let (ta, tb) = (batch::decode(&ra, a)?.publishTime, batch::decode(&rb, b)?.publishTime);
    let [fa, fb] = feeds.map(|f| format!("{f:#x}"));
    judge(ctx, id, [Feed::new(fa, ta, max_age_s), Feed::new(fb, tb, max_age_s)], block_time)
}

/// Лента цены на блоке: подпись, время цены и предел возраста из контракта (секунды).
pub struct Feed {
    label: String,
    publish_time: u64,
    max_age_s: u64,
}

impl Feed {
    /// Лента из ответов контрактов (время больше u64 — как u64::MAX). Ошибок нет.
    pub fn new(label: String, time: U256, max_age_s: u64) -> Self {
        Feed { label, publish_time: u64::try_from(time).unwrap_or(u64::MAX), max_age_s }
    }
}

/// Что делает: решение по запасу лент (см. шапку). Принимает: окружение, id DEX, ленты, время блока. Возвращает: None —
/// запас каждой ленты не меньше настройки; Some — худшая лента. Ошибки: чтение настройки (кроме «не задана»).
pub fn judge(ctx: &Ctx, id: &str, feeds: [Feed; 2], block_time: u64) -> GatewayResult<Option<OracleStale>> {
    let setting = match ctx.dex_int(MARGIN, id) {
        Ok(v) => Some(v),
        Err(e) if e.code == ErrorCode::NotConfigured => None,
        Err(e) => return Err(e),
    };
    let margin = |f: &Feed| i128::from(f.publish_time) + i128::from(f.max_age_s) - i128::from(block_time);
    let [a, b] = feeds;
    let worst = if margin(&b) < margin(&a) { b } else { a };
    let left = margin(&worst);
    let fresh = setting.is_some_and(|s| left >= i128::from(s));
    Ok((!fresh).then(|| OracleStale {
        feed: worst.label,
        publish_time: worst.publish_time,
        max_age_s: worst.max_age_s,
        block_time,
        margin_s: i64::try_from(left).unwrap_or(i64::MIN),
        setting_s: setting,
    }))
}

/// Что делает: текст причины по фактам свежести. Ошибок нет.
fn text(s: &OracleStale) -> String {
    let want = s
        .setting_s
        .map(|v| format!("{MARGIN} ({v} с)"))
        .unwrap_or_else(|| format!("{MARGIN} не задана"));
    format!(
        "цена оракула устарела: запас {} с < {want}, лента {}, время цены {}, предел {} с, время блока {}",
        s.margin_s, s.feed, s.publish_time, s.max_age_s, s.block_time
    )
}

/// Что делает: своя причина «цена оракула устарела» у пула (Р1). Принимает: запись пула. Возвращает: текст или None
/// (не OraclePmm, цена свежая или вид без проверки свежести). Ошибок нет.
pub fn why(e: &Entry) -> Option<String> {
    match &e.pool.state {
        PoolState::OraclePmm(d) if !d.feasible => d.stale.as_ref().map(text),
        _ => None,
    }
}

/// Что делает: событие dex.oracle_stale на переходе состояния свежести пула (см. шапку). Принимает: окружение пачки,
/// новую запись (до записи в реестр — прежняя читается из реестра). Ошибок нет (канал ядра закрыт — запись в журнал).
pub fn watch(p: &Pools, e: &Entry) {
    let now = stale_of(e);
    let before = p.reg.entry(&e.pool.reference).map(|x| stale_of(&x));
    let changed = match before {
        Some(b) => b.is_some() != now.is_some(),
        None => now.is_some(),
    };
    if !changed {
        return;
    }
    let what = match &now {
        Some(s) => text(s),
        None => "цена оракула снова свежая — пул котируется".to_string(),
    };
    let msg = format!("{} {} ({}): {what}", e.family.title, e.ticker, label(&e.pool.reference));
    let (out, ctx) = (p.out.clone(), p.ctx.clone());
    tokio::spawn(async move {
        ctx.log(Level::Warn, "dex.pool", msg.clone(), None).await;
        let ev = MarketEvent::Notice {
            venue: ctx.venue(),
            code: CODE.to_string(),
            text: msg,
        };
        if out.send(ev).await.is_err() {
            let why = format!("Уведомление {CODE} не ушло — канал событий ядру закрыт");
            ctx.log(Level::Warn, "dex.pool", why, None).await;
        }
    });
}

/// Факты устаревшей цены у записи (None — не OraclePmm или свежая). Ошибок нет.
fn stale_of(e: &Entry) -> Option<OracleStale> {
    match &e.pool.state {
        PoolState::OraclePmm(d) => d.stale.clone(),
        _ => None,
    }
}
