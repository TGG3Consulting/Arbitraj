//! Файл: venues/bsc_dex/check/probe_fail.rs
//! Что делает: решение 597 — почему проба налога пула не даёт замера, и когда такой пул вне отбора кругов DEX ↔ DEX.
//! Раньше пул, чей обмен в пробе откатывается всегда (KyberSwap Elastic), или пул без пути исполнения вечно «ждал»: газа и
//! налога нет, причина не видна, его круги занимали места отбора. Факт пула probe_fail (check/state_facts.rs):
//! - откат пробы: первый — счёт 1, «ждёт»; второй подряд НА ДРУГОМ блоке — счёт 2, вне отбора с причиной; тот же блок счёт
//!   не меняет; «ответ не по ABI» (ABI_*), помеха узла и незаданная настройка — тоже;
//! - откат, поднятый с диска (решение 583), — счёт 0: перезапуск сам пул не исключает;
//! - нет пути исполнения — сразу вне отбора: у вида нет шага исполнителя (NoPath::Kind) или его нет у СВЕРЕННОЙ версии
//!   (NoPath::Version). Метку ставит само место отказа (check/probe_exec.rs no_path, no_route), а не текст ошибки: Р8.
//!   Версия не сверена — метки нет, «ждёт». Сменилась версия исполнителя кошелька или любая настройка — снова «ждёт»,
//!   проба сразу: Р9, И2;
//! - удачная проба — None, пул снова в отборе.
//!
//! Метка идёт рядом с ошибкой через task_local (watch — вокруг пробы одного пула); вне watch она ничего не делает.
//! Котировка и сделка не меняются: пул без газа и налога select не берёт и раньше.
//! Кто вызывает: check/taxes_one.rs (watch, revert, no_path), check/probe_exec.rs (marked, verified),
//! check/facts_record.rs (disk), quote/cycle_grade.rs (refusal).
//! От чего зависит: check/state_facts.rs, check/facts_use.rs (Origin), ctx.rs (exec_info), exec/executor/code.rs (Version).
//! Настройки: нет.

use std::cell::Cell;
use std::future::Future;

use crate::gateway::errors::GatewayError;

use super::super::ctx::Ctx;
use super::super::exec::executor::code::Version;
use super::super::pools::registry::Entry;
use super::facts_use::Origin;
use super::state::PoolFacts;

/// Ответы пробы не по ABI (check/probe.rs) — не откат: счёт не меняют.
pub const ABI_QUOTE: &str = "ответ квотера или баланса не по ABI";
pub const ABI_BALANCE: &str = "ответ баланса не по ABI";
/// Сколько откатов подряд (каждый на своём блоке) исключают пул из отбора: один бывает случайным.
const OUT: u32 = 2;

/// Почему у пула нет пути исполнения.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPath {
    /// У вида пула нет шага контракта-исполнителя.
    Kind,
    /// Шага (или обратного вызова) нет у этой сверенной версии исполнителя при этих настройках (поколение хранилища):
    /// причиной бывает и настройка — dex.pool_implementation, dex.v3_swap_callback.
    Version { version: Version, settings: u64 },
}

/// Последний неудачный итог пробы пула.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeFail {
    pub why: String,
    pub block: u64,
    /// Откатов подряд на разных блоках; 0 — факт с диска или нет пути.
    pub count: u32,
    pub path: Option<NoPath>,
}

tokio::task_local! {
    static MARK: Cell<Option<NoPath>>;
}

/// Проба `probe` со сбором метки «нет пути». Возвращает: (итог пробы, метка). Ошибок нет.
pub async fn watch<T>(probe: impl Future<Output = T>) -> (T, Option<NoPath>) {
    let inner = async {
        let got = probe.await;
        (got, MARK.with(Cell::take))
    };
    MARK.scope(Cell::new(None), inner).await
}

/// Отказ «нет пути» с меткой (None — версия не сверена, метки нет). Возвращает ту же ошибку. Ошибок иных нет.
pub fn marked(path: Option<NoPath>, err: GatewayError) -> GatewayError {
    let _ = MARK.try_with(|m| m.set(path));
    err
}

/// Метка для сверенной версии исполнителя при текущих настройках. Ошибок нет.
pub fn at(ctx: &Ctx, version: Version) -> NoPath {
    NoPath::Version {
        version,
        settings: ctx.settings.generation(),
    }
}

/// Метка по сверенной версии исполнителя кошелька; None — исполнителя нет или версия не сверена. Ошибок нет.
pub fn verified(ctx: &Ctx) -> Option<NoPath> {
    ctx.exec_info().and_then(|(_, v)| v).map(|v| at(ctx, v))
}

/// Проба откатилась: налоги пула не измерены, счёт — см. шапку. Принимает: факты, причину, блок, источник. Ошибок нет.
pub fn revert(f: &mut PoolFacts, why: &str, block: u64, origin: Option<Origin>) {
    (f.taxes, f.origin) = (None, origin.or(f.origin));
    if [ABI_QUOTE, ABI_BALANCE].contains(&why) {
        return;
    }
    let count = match f.probe_fail.as_ref().filter(|p| p.path.is_none()) {
        Some(p) if p.count > 0 && p.block == block => p.count,
        Some(p) => p.count.saturating_add(1),
        None => 1,
    };
    f.probe_fail = Some(ProbeFail {
        why: why.into(),
        block,
        count,
        path: None,
    });
}

/// Пути исполнения нет. Возвращает: изменился ли факт (то же самое поколение итогов не сбрасывает). Ошибок нет.
pub fn no_path(f: &mut PoolFacts, why: &str, block: u64, path: NoPath) -> bool {
    if f.probe_fail
        .as_ref()
        .is_some_and(|p| p.path == Some(path) && p.why == why)
    {
        return false;
    }
    f.probe_fail = Some(ProbeFail {
        why: why.into(),
        block,
        count: 0,
        path: Some(path),
    });
    true
}

/// Откат, поднятый с диска: причина известна, счёта нет. Ошибок нет.
pub fn disk(text: &str, origin: Origin) -> ProbeFail {
    let (Origin::Disk { block, .. } | Origin::Probe { block, .. }) = origin;
    ProbeFail {
        why: text.into(),
        block,
        count: 0,
        path: None,
    }
}

/// Почему пул вне отбора кругов; None — годен или ждёт пробы. Принимает: окружение, запись, факты. Ошибок нет.
pub fn refusal(ctx: &Ctx, e: &Entry, f: &PoolFacts) -> Option<String> {
    let p = f.probe_fail.as_ref()?;
    match p.path {
        Some(NoPath::Kind) => e.family.executor_kind.is_none().then(|| p.why.clone()),
        Some(path) => (verified(ctx) == Some(path)).then(|| p.why.clone()),
        None => (p.count >= OUT)
            .then(|| format!("проба налога откатилась {} раза подряд: {}", p.count, p.why)),
    }
}
