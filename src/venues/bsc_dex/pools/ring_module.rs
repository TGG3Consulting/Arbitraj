//! Файл: venues/bsc_dex/pools/ring_module.rs
//! Что делает: решение 705 — модуль Ring (contracts/RingAdapter.sol, вид ring_few_v5) перед отправкой шага BASIN: код по адресу
//! dex.router — из dex.module_runtime_hashes, его factory() и few() — фабрики этой DEX. Код контракта неизменяем (обновления и
//! самоуничтожения в нём нет), поэтому удачная сверка помнится до смены адреса, хешей или фабрик: перед следующими сделками
//! запроса к узлу нет. Неудача не помнится.
//! Кто вызывает: pools/verify.rs (warm — в фоне, при подключении пулов), exec/solidly_gate.rs (fresh_cap). От чего зависит: pools/{direct_module, nami_batch, ring_profile}.rs, ctx.rs.
//! Настройки: dex.router, dex.module_runtime_hashes, dex.factory, dex.few_factory [DEX].

use std::collections::{BTreeSet, HashSet};
use std::sync::{LazyLock, Mutex, PoisonError};

use alloy_primitives::{Address, B256};
use serde_json::Value;

use super::super::ctx::Ctx;
use super::super::settings_epoch;
use super::{direct_module, families::Family, nami_batch as batch};
use crate::gateway::errors::{ErrorCode, GatewayResult};

alloy::sol! {
    interface IRingModule {
        function factory() external view returns (address);
        function few() external view returns (address);
    }
}

/// Сверенное: площадка, модуль, допустимые хеши, [фабрика пар, фабрика Few].
type Key = (&'static str, Address, Vec<B256>, [Address; 2]);

static CHECKED: LazyLock<Mutex<HashSet<Key>>> = LazyLock::new(Default::default);

/// Что должно стоять по настройкам DEX `id`. Ошибки: NotConfigured — с именем настройки.
fn wanted(ctx: &Ctx, id: &str) -> GatewayResult<Key> {
    let roles = [ctx.dex_addr("dex.factory", id)?, ctx.dex_addr("dex.few_factory", id)?];
    Ok((ctx.place.id, ctx.dex_addr("dex.router", id)?, direct_module::configured(ctx, id)?, roles))
}

/// Модуль DEX `id` с этими настройками уже сверен — узел не нужен. Ошибки: NotConfigured.
pub fn known(ctx: &Ctx, id: &str) -> GatewayResult<bool> {
    Ok(CHECKED.lock().unwrap_or_else(PoisonError::into_inner).contains(&wanted(ctx, id)?))
}

/// Решение 707: та же сверка в фоне, при подключении пулов Ring, — чтобы перед первой сделкой узел не спрашивать. Не вышло — сверит
/// отправка (solidly_gate.rs), причину назовёт она. Ошибок нет.
pub(super) async fn warm(ctx: &Ctx, families: impl Iterator<Item = &'static Family>) {
    let ids: BTreeSet<&'static str> = families.filter(|f| f.executor_kind.is_some()).map(|f| f.id).collect();
    for id in ids {
        if known(ctx, id).unwrap_or(true) {
            continue;
        }
        if let Ok(at) = super::nami::block(ctx, "latest").await {
            let _ = check(ctx, id, &at).await;
        }
    }
}

/// Сверка модуля DEX `id` на блоке `at` (см. шапку). Ошибки: NotConfigured; InvalidAddress — код не из списка; NotApplicable —
/// модуль привязан к другим фабрикам; StaleData — настройки сменились; узел.
pub async fn check(ctx: &Ctx, id: &str, at: &Value) -> GatewayResult<()> {
    let generation = ctx.settings.generation();
    let key = wanted(ctx, id)?;
    direct_module::verify_code(ctx, id, key.1, at).await?;
    let calls = [batch::view(at, key.1, IRingModule::factoryCall {}), batch::view(at, key.1, IRingModule::fewCall {})];
    let [factory, few] = batch::read(ctx, calls).await?;
    let bound = [batch::decode(&factory, IRingModule::factoryCall {})?, batch::decode(&few, IRingModule::fewCall {})?];
    settings_epoch::check(ctx, generation)?;
    if bound != key.3 {
        return Err(ctx.err(ErrorCode::NotApplicable, format!("Ring {id}: модуль {:#x} привязан к другим фабрикам", key.1)));
    }
    CHECKED.lock().unwrap_or_else(PoisonError::into_inner).insert(key);
    Ok(())
}
