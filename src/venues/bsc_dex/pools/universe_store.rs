//! Файл: venues/bsc_dex/pools/universe_store.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, 4.1.1 проекта «Хранение») — найденные пулы вселенной и место чтения в
//! SQLite (форма — как storage/venue_state.rs), чтобы после перезапуска продолжать, а не начинать заново:
//! - uni_pool — пул вселенной: вид (id DEX), адрес, токены, источник (перечисление / хвост / импорт), блок, жив ли
//!   (оба резерва > 0 на момент чтения); id записи — «вид:адрес»;
//! - uni_last — место чтения по (вид, источник): у перечисления — следующий индекс allPairs, у хвоста — следующий блок;
//! - uni_on — пул прошёл предотбор по ликвидности (universe_screen.rs) — после перезапуска и пересборки сеанса
//!   подключается снова (universe_attach.rs), без повторного предотбора; тело — запись пула (как uni_pool), чтобы не
//!   читать все пулы вида (миллионы у V2 BSC).
//!
//! Этап 2б (суд по review-2 п. 5.2): всё это — в ОТДЕЛЬНОМ файле universe.sqlite со своим соединением
//! (storage/universe_db.rs), а не в основной базе учёта (venue_state): запись миллионов пар не стоит в очереди основной
//! базы.
//!
//! Порядок записи: сначала пулы куска, потом место — сбой между ними лишь заставит перечитать кусок (повтор
//! идемпотентен: та же запись по тому же id). Старый бинарь файл universe.sqlite не открывает.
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
    /// Синглтоны (V4, Infinity): PoolId в менеджере `address` (этап 2б); у пулов со своим адресом — None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<alloy_primitives::B256>,
}

impl UniPool {
    /// Ключ записи: «вид:адрес» или «вид:PoolId» у синглтонов. Ошибок нет.
    pub fn key(&self) -> String {
        match self.id {
            Some(id) => format!("{}:{id:#x}", self.family),
            None => format!("{}:{:#x}", self.family, self.address),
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
