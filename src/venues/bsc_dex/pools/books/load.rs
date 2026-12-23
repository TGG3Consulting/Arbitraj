//! Файл: venues/bsc_dex/pools/books/load.rs
//! Что делает: решение 585 ч. 4 (группа 1) — чтение книг ончейн Clober V1 / Lighter V1 / Mangrove по виду:
//! • rule — постоянное рынка (код ролей, пара, лоты, id, tickSpacing) — читается один раз на поколение настроек, фоном
//!   при первом чтении пула или проверке кандидата; контракты ролей неизменяемы (не прокси);
//! • load — книга на блоке: Lighter — 1 запрос, Mangrove — 1 пачка, Clober — 1 пачка, пока книга в окне (clober_walk.rs);
//! • gate — перед отправкой сделки: код модуля шага (dex.module_runtime_hashes) на последнем блоке, 1 запрос. Книга там
//!   не перечитывается: её свежесть держат предторговое чтение, минимум выхода модуля и симуляция общего пути.
//!
//! Кто вызывает: pools/load.rs, pools/module_kinds/{needs, verify, gate}.rs.
//! От чего зависит: pools/books/{clober_v1, clober_walk, lighter_v1, mangrove, read}.rs, pools/{direct_module, verify_woo}.rs.
//! Настройки: required ниже.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use alloy_primitives::Address;
use serde_json::{Value, json};

use crate::core::types::book_levels::{LevelBook, Rule};
use crate::core::types::{PoolRef, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::super::ctx::Ctx;
use super::super::super::node::call::block_tag;
use super::super::families::Family;
use super::super::family_variant::Variant;
use super::super::registry::{Entry, Registry};
use super::super::verify::{Candidate, Verdict};
use super::before_order;

/// Рынок: площадка, id DEX, адрес рынка, пара.
type Key = (&'static str, &'static str, Address, (Address, Address));

/// Поколение настроек и правило вида по рынку.
type Rules = HashMap<Key, (u64, Rule)>;

/// Постоянное проверенных рынков.
static RULES: LazyLock<Mutex<Rules>> = LazyLock::new(Default::default);

/// Настройки, без которых вид книги не подключается (families.rs required): роли рынка, модуль шага (dex.load_batch — настройка площадки); Lighter и
/// Mangrove — ещё dex.quoter (роутер Lighter / MgvReader). Ошибок нет.
pub fn required(v: Variant) -> Vec<&'static str> {
    let mut list = vec!["dex.factory", "dex.factory_runtime_hash", "dex.router", "dex.module_runtime_hashes"];
    if v != Variant::CloberV1 {
        list.extend(["dex.quoter", "dex.quoter_runtime_hash"]);
    }
    list
}

/// Постоянное рынка из памяти или полной проверкой (см. шапку). Ошибки: NotApplicable — рынок не подтверждён или вид не
/// книга; NotConfigured; StaleData — настройки сменились во время чтения; узел.
async fn rule(ctx: &Ctx, f: &Family, key: Key) -> GatewayResult<Rule> {
    let generation = ctx.settings.generation();
    let hit = RULES.lock().unwrap_or_else(PoisonError::into_inner).get(&key).cloned();
    if let Some((_, r)) = hit.filter(|(g, _)| *g == generation) {
        return Ok(r);
    }
    let (m, pair) = (key.2, key.3);
    let at = super::super::nami::block(ctx, "latest").await?;
    let got = match f.variant {
        Variant::CloberV1 => Box::pin(super::clober_v1::fixed(ctx, f, m, pair, &at)).await,
        Variant::LighterV1 => Box::pin(super::lighter_v1::fixed(ctx, f, m, pair, &at)).await,
        Variant::Mangrove => Box::pin(super::mangrove::fixed(ctx, f, m, pair, &at)).await,
        _ => Err(super::read::bad(ctx, f.id)),
    }?;
    super::super::super::settings_epoch::check(ctx, generation)?;
    RULES.lock().unwrap_or_else(PoisonError::into_inner).insert(key, (generation, got.clone()));
    Ok(got)
}

/// Что делает: книга рынка `m` пары `pair` на блоке `at` (номер, хеш или «latest»). Возвращает: LevelBook. Ошибки: как у
/// rule и чтения вида; StaleData — постоянное рынка сменилось (забыто, следующее чтение проверит заново).
pub(super) async fn load(ctx: &Ctx, f: &Family, m: Address, pair: (Address, Address), at: &Value) -> GatewayResult<LevelBook> {
    let generation = ctx.settings.generation();
    let key = (ctx.place.id, f.id, m, pair);
    let rule = rule(ctx, f, key).await?;
    let tokens = [pair.0, pair.1];
    let book = match f.variant {
        Variant::CloberV1 => Box::pin(super::clober_walk::load(ctx, f, m, tokens, rule, at)).await,
        Variant::LighterV1 => Box::pin(super::lighter_v1::load(ctx, f, m, tokens, rule, at)).await,
        _ => Box::pin(super::mangrove::load(ctx, f, m, tokens, rule, at)).await,
    };
    if book.as_ref().is_err_and(|e| e.code == ErrorCode::StaleData) {
        RULES.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
    }
    super::super::super::settings_epoch::check(ctx, generation)?;
    book
}

/// Состояние пула-книги `r` на блоке `block` для load.rs state (Loaded без тиков). Перед ордером цена вышла из окна —
/// пул `r` реестра на внеочередное фоновое чтение (settle_reread.rs). Ошибки: как load.
pub(in crate::venues::bsc_dex::pools) async fn loaded(ctx: &Ctx, reg: &Registry, f: &Family, r: &PoolRef, pair: (Address, Address), block: u64) -> GatewayResult<super::super::load::Loaded> {
    let got = Box::pin(load(ctx, f, r.address(), pair, &json!(block_tag(block)))).await;
    if got.as_ref().is_err_and(|e| before_order::active() && e.message.contains(before_order::LEFT)) {
        reg.holds().reread(reg, r, block);
    }
    let b = got?;
    Ok(super::super::load::Loaded { state: PoolState::Levels(Box::new(b)), ticks: None, bins: None, fee_pips: None })
}

/// Проверка кандидата книги: рынок подтверждён, книга читается и не пуста. Возвращает: итог (Taken — PoolRef::Multi
/// {рынок, пара}). Ошибок нет.
pub(in crate::venues::bsc_dex::pools) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    let Ok(contract) = c.pool.parse::<Address>() else {
        return Verdict::Rejected(format!("{}: нужен адрес рынка", c.family.title));
    };
    let (token0, token1) = super::super::discover::sorted(c.coin, c.quote);
    let check = async {
        let at = super::super::nami::block(ctx, "latest").await?;
        if load(ctx, c.family, contract, (token0, token1), &at).await?.empty() {
            return Err(ctx.err(ErrorCode::NotApplicable, format!("{}: у пары нет открытых заявок", c.family.title)));
        }
        Ok(PoolRef::Multi { contract, token0, token1 })
    }
    .await;
    match check {
        Ok(p) => Verdict::Taken(Box::new(super::super::verify_woo::found(c, p))),
        Err(e) if e.code == ErrorCode::NotApplicable => Verdict::Rejected(e.message),
        Err(e) => Verdict::Failed(e.message),
    }
}

/// Перед отправкой: код модуля шага = dex.module_runtime_hashes на последнем блоке (1 запрос). Ошибки: InvalidAddress —
/// код не тот; NotConfigured; узел.
pub(in crate::venues::bsc_dex) async fn gate(ctx: &Ctx, e: &Entry) -> GatewayResult<()> {
    let module = ctx.dex_addr("dex.router", e.family.id)?;
    super::super::direct_module::verify_code(ctx, e.family.id, module, &json!("latest")).await
}
