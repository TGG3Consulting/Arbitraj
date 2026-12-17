//! Файл: venues/bsc_dex/pools/universe_store.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, 4.1.1 проекта «Хранение») — найденные пулы вселенной и место чтения в
//! SQLite (форма — как storage/venue_state.rs), чтобы после перезапуска продолжать, а не начинать заново:
//! - uni_pool — пул вселенной: вид (id DEX), адрес, токены, источник (перечисление / хвост / импорт), блок, жив ли
//!   (оба резерва > 0 на момент чтения); id записи — «вид:адрес»;
//! - uni_last — место чтения по (вид, источник): у перечисления — следующий индекс allPairs, у хвоста — следующий блок;
//! - uni_on — пул прошёл предотбор по ликвидности (universe_screen.rs) — после перезапуска и пересборки сеанса
//!   подключается снова (universe_attach.rs), без повторного предотбора; тело — запись пула (как uni_pool), чтобы не
//!   читать все пулы вида (миллионы у V2 BSC);
//! - uni_sleep (этап 2в, 4.1.2 «пробуждение спящих») — пул ниже порога предотбора; id — адрес пула (у синглтона —
//!   PoolId), тело — записи пулов этого адреса (у многотокенного пула — по паре): событие добавления ликвидности с этим
//!   адресом (universe_wake.rs) находит пул одним чтением по ключу, без перебора uni_pool.
//!
//! Этап 2б (review-2 п. 5.2): всё это — в ОТДЕЛЬНОМ файле universe.sqlite со своим соединением (storage/universe_db.rs).
//! Порядок записи: пулы куска, потом место — сбой между ними лишь заставит перечитать кусок (та же запись по id).
//! Кто вызывает: pools/universe_enum.rs, pools/universe_tail.rs, pools/universe_import.rs, pools/universe.rs.
//! От чего зависит: ctx.rs, storage/universe_db.rs, serde.
//! Настройки: нет.

use alloy_primitives::Address;
use serde::{Deserialize, Serialize};

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::universe_db::{self, UniDb};

use super::super::ctx::Ctx;

/// Вид записи пула вселенной (id — «вид:адрес»).
const POOL: &str = "uni_pool";
/// Вид записи места чтения (id — «вид:источник»).
const LAST: &str = "uni_last";
/// Вид записи «пул прошёл предотбор» (id — «вид:адрес» или «вид:PoolId» у синглтонов).
const ON: &str = "uni_on";
/// Вид записи «пул спит» (id — адрес или PoolId, тело — список пулов).
const SLEEP: &str = "uni_sleep";

/// Источник пула вселенной.
pub const SRC_ENUM: &str = "enum";
pub const SRC_TAIL: &str = "tail";
pub const SRC_IMPORT: &str = "import";
pub const SRC_HUB: &str = "hub";

/// Пул вселенной (адрес и токены — с узла сети или из импорта; состояние — не здесь, его читает подключение).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniPool {
    /// id DEX (вид пула из настроек DEX сети).
    pub family: String,
    pub address: Address,
    pub token0: Address,
    pub token1: Address,
    /// Источник: SRC_ENUM, SRC_TAIL, SRC_IMPORT, SRC_HUB.
    pub source: String,
    /// Блок, на котором пул найден (у перечисления — блок чтения; у хвоста — блок события создания).
    pub block: u64,
    /// Оба резерва > 0 на момент чтения (у хвоста и импорта — true до предотбора).
    pub live: bool,
    /// Синглтоны (V4, Infinity): PoolId в менеджере `address`; у пулов со своим адресом — None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<alloy_primitives::B256>,
    /// Этап 2в: пара многотокенного пула (Balancer, Curve и др., 3+ токена) — запись на пару, ключ с парой; ссылка —
    /// PoolRef::Multi при dex.multi_pair = да у DEX (multi_pair.rs). У пулов двух токенов — false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi: bool,
    /// Этап 2в: ключ пула для проверки, если это не адрес пула (пара справочника Bancor «a/b», PoolId пула Infinity
    /// Stable в крючке): проверка и подключение — по нему, без предотбора (universe_state.rs Direct).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cand: Option<String>,
}

impl UniPool {
    /// Ключ записи: «вид:адрес» или «вид:PoolId» у синглтонов. Ошибок нет.
    pub fn key(&self) -> String {
        if let Some(c) = &self.cand {
            return format!("{}:{c}|{:#x}|{:#x}", self.family, self.token0, self.token1);
        }
        match (self.id, self.multi) {
            (Some(id), _) => format!("{}:{id:#x}", self.family),
            (None, true) => format!("{}:{:#x}|{:#x}|{:#x}", self.family, self.address, self.token0, self.token1),
            (None, false) => format!("{}:{:#x}", self.family, self.address),
        }
    }

    /// Ключ спящего: PoolId синглтона или адрес пула (как в событии добавления ликвидности). Ошибок нет.
    pub fn sleep_key(&self) -> String {
        match self.id {
            Some(id) => format!("{id:#x}"),
            None => format!("{:#x}", self.address),
        }
    }
}

/// Файл вселенной окружения. Ошибки: Internal — файл не открылся.
fn db(ctx: &Ctx) -> GatewayResult<UniDb> {
    universe_db::of(ctx.journal.db()).map_err(|e| internal(ctx, "universe.sqlite", e))
}

/// Ошибка базы с текстом для журнала. Ошибок нет.
fn internal(ctx: &Ctx, what: &str, e: impl std::fmt::Display) -> crate::gateway::errors::GatewayError {
    ctx.err(ErrorCode::Internal, format!("вселенная DEX ↔ DEX, SQLite ({what}): {e}"))
}

/// Сохраняет пулы куска (повтор — та же запись). Ошибки: Internal — база.
pub async fn save_pools(ctx: &Ctx, pools: &[UniPool]) -> GatewayResult<()> {
    if pools.is_empty() {
        return Ok(());
    }
    let mut rows = Vec::with_capacity(pools.len());
    for p in pools {
        let body = serde_json::to_string(p).map_err(|e| internal(ctx, "пул", e))?;
        rows.push((p.key(), body));
    }
    db(ctx)?
        .save_many(ctx.place.id, POOL, rows)
        .await
        .map_err(|e| internal(ctx, "пулы", e))
}

/// Пулы вселенной вида `family` (все источники). Ошибки: Internal — база или запись не разобрана.
pub async fn load_pools(ctx: &Ctx, family: &str) -> GatewayResult<Vec<UniPool>> {
    let rows = db(ctx)?
        .list(ctx.place.id, POOL, &format!("{family}:"))
        .await
        .map_err(|e| internal(ctx, "пулы", e))?;
    rows.into_iter()
        .map(|(id, body)| serde_json::from_str(&body).map_err(|e| internal(ctx, &id, e)))
        .collect()
}

/// Место чтения (вид, источник). None — не читалось. Ошибки: Internal — база, запись не число.
pub async fn last(ctx: &Ctx, family: &str, source: &str) -> GatewayResult<Option<u64>> {
    let id = format!("{family}:{source}");
    let got = db(ctx)?
        .load(ctx.place.id, LAST, &id)
        .await
        .map_err(|e| internal(ctx, &id, e))?;
    got.map(|s| s.parse().map_err(|_| internal(ctx, &id, format!("«{s}» не число"))))
        .transpose()
}

/// Сдвигает место чтения (вид, источник) — после записи пулов куска. Ошибки: Internal — база.
pub async fn set_last(ctx: &Ctx, family: &str, source: &str, at: u64) -> GatewayResult<()> {
    let id = format!("{family}:{source}");
    db(ctx)?
        .save_many(ctx.place.id, LAST, vec![(id.clone(), at.to_string())])
        .await
        .map_err(|e| internal(ctx, &id, e))
}

/// Отмечает пулы, прошедшие предотбор (ключ UniPool::key → запись пула). Ошибки: Internal — база.
pub async fn set_on(ctx: &Ctx, rows: Vec<(String, String)>) -> GatewayResult<()> {
    if rows.is_empty() {
        return Ok(());
    }
    db(ctx)?.save_many(ctx.place.id, ON, rows).await.map_err(|e| internal(ctx, "uni_on", e))
}

/// Пулы вида `family`, прошедшие предотбор. Ошибки: Internal — база или запись не разобрана.
pub async fn on_pools(ctx: &Ctx, family: &str) -> GatewayResult<Vec<UniPool>> {
    let rows = db(ctx)?
        .list(ctx.place.id, ON, &format!("{family}:"))
        .await
        .map_err(|e| internal(ctx, "uni_on", e))?;
    rows.into_iter()
        .map(|(id, body)| serde_json::from_str(&body).map_err(|e| internal(ctx, &id, e)))
        .collect()
}

/// Отмечает спящих (ниже порога предотбора): по ключу sleep_key — список пулов (пары одного адреса вместе; повтор —
/// та же запись). Ошибки: Internal — база.
pub async fn set_sleep(ctx: &Ctx, pools: &[UniPool]) -> GatewayResult<()> {
    let mut by: std::collections::BTreeMap<String, Vec<&UniPool>> = Default::default();
    for p in pools {
        by.entry(p.sleep_key()).or_default().push(p);
    }
    let mut rows = Vec::with_capacity(by.len());
    for (k, list) in by {
        rows.push((k, serde_json::to_string(&list).map_err(|e| internal(ctx, "uni_sleep", e))?));
    }
    if rows.is_empty() {
        return Ok(());
    }
    db(ctx)?.save_many(ctx.place.id, SLEEP, rows).await.map_err(|e| internal(ctx, "uni_sleep", e))
}

/// Спящие пулы адреса (или PoolId) `key`; нет — пусто. Ошибки: Internal — база или запись не разобрана.
pub async fn sleeping(ctx: &Ctx, key: &str) -> GatewayResult<Vec<UniPool>> {
    let got = db(ctx)?.load(ctx.place.id, SLEEP, key).await.map_err(|e| internal(ctx, key, e))?;
    got.map(|b| serde_json::from_str(&b).map_err(|e| internal(ctx, key, e)))
        .transpose()
        .map(Option::unwrap_or_default)
}

/// Снимает пулы адресов `keys` из спящих (прошли предотбор): пустой список по ключу. Ошибки: Internal — база.
pub async fn clear_sleep(ctx: &Ctx, keys: Vec<String>) -> GatewayResult<()> {
    if keys.is_empty() {
        return Ok(());
    }
    let rows = keys.into_iter().map(|k| (k, "[]".to_string())).collect();
    db(ctx)?.save_many(ctx.place.id, SLEEP, rows).await.map_err(|e| internal(ctx, "uni_sleep", e))
}
