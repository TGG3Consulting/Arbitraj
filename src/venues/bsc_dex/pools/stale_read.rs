//! Файл: venues/bsc_dex/pools/stale_read.rs
//! Что делает: решение 298 — перечитывание пула по событию на блоке события опоздало: у своего узла (не архивного,
//! хранит состояние только последних блоков) состояния этого блока уже нет — ответ −32000 «historical state … is not
//! available» / «missing trie node» (errors.rs → StaleData). Такая ошибка НЕ рвёт сессию пачки: пул (пара
//! многомонетного пула) уже отмечен недостоверным (в котировки и сделки не идёт), одна запись в журнал на постановку
//! в очередь, пул встаёт в очередь повторного чтения пачки (Members.missing) и перечитывается на новых блоках
//! существующим механизмом (reload.rs retry — на голове, но не раньше synced_block записи, reload_many.rs at_fresh;
//! события до блока чтения пропускаются, registry.rs has_applied). Пока пул в очереди, события, требующие
//! перечитывания, узел не спрашивают и журнал не пишут: их позиция отмечается (defer), повтор прочитает не раньше неё.
//! Незаданная настройка одного пула (NotConfigured с именем настройки — например dex.block_interval_ms у Fraxswap /
//! Algebra на сети не BSC или другая настройка площадки) тоже НЕ рвёт сессию пачки: пул недостоверен, запись в журнал,
//! очередь повтора; исчерпав попытки, пул бросается до задания этой настройки (reload.rs, revive.rs).
//! Прочие ошибки чтения — как раньше: конец сессии пачки.
//! Кто вызывает: pools/listen_log.rs (is_stale, note, defer), pools/listen_site.rs (то же, решение 295),
//! pools/session.rs (requeue, waiting).
//! От чего зависит: gateway/errors.rs (ErrorCode::StaleData), reload.rs (Missing), revive.rs (Abandoned), registry.rs.
//! Настроек нет (повтор — dex.pool_load_retries через reload.rs).

use crate::core::types::PoolRef;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::storage::journal::Level;

use super::listen::Pools;
use super::registry::{Entry, Registry};
use super::reload::Missing;
use super::revive::Abandoned;

/// Что делает: ошибка чтения — «данные на этом блоке недоступны / устарели» (лечится чтением на более свежем блоке).
/// Принимает: ошибку шлюза. Возвращает: true — StaleData (у узла нет состояния блока, errors.rs). Ошибок нет.
pub fn is_stale(e: &GatewayError) -> bool {
    e.code == ErrorCode::StaleData
}

/// Что делает: ошибка чтения — не задана настройка этого пула (NotConfigured с именем настройки): касается только его,
/// сессию пачки не рвёт. Принимает: ошибку шлюза. Возвращает: true — такая ошибка. Ошибок нет.
pub fn is_setting(e: &GatewayError) -> bool {
    e.code == ErrorCode::NotConfigured && e.setting.is_some()
}

/// Что делает: запись в журнал — пул не перечитан по событию из-за незаданной настройки, недостоверен, подписка пачки
/// не прерывается. Принимает: окружение, имя вида, тикер, ошибку. Ошибок нет.
pub async fn note_setting(p: &Pools, title: &str, ticker: &str, why: &GatewayError) {
    let msg = format!(
        "{title} {ticker}: перечитать пул по событию не удалось — {} Пул недостоверен (в котировки и сделки не идёт) \
         и вернётся в чтение, когда настройку зададут; подписка пачки не прерывается.",
        why.message
    );
    p.ctx.log(Level::Warn, "dex.pool", msg, None).await;
}

/// Что делает: запись в журнал — пул не перечитан на блоке события, недостоверен, повтор на новых блоках без обрыва
/// подписки (одна на постановку в очередь). Принимает: окружение, запись пула, блок чтения, ошибку узла. Ошибок нет.
pub async fn note(p: &Pools, e: &Entry, block: u64, why: &GatewayError) {
    let msg = format!(
        "{} {}: перечитать пул на блоке события {block} не удалось — у узла {} уже нет состояния этого блока \
         (узел не архивный). Пул недостоверен (в котировки и сделки не идёт) и перечитывается на новых блоках; \
         подписка пачки не прерывается. Ответ узла: {}",
        e.family.title,
        e.ticker,
        super::super::place_label::network(&p.ctx),
        why.message
    );
    p.ctx.log(Level::Warn, "dex.pool", msg, None).await;
}

/// Что делает: пул `i` пачки — в очередь повторного чтения (попытки заново). Уже ждёт — без второй записи; был брошен
/// (попытки исчерпаны) — снят из брошенных, чтобы не числиться дважды. Принимает: ждущие, брошенные, индекс пула.
/// Ошибок нет.
pub fn requeue(missing: &mut Vec<Missing>, abandoned: &mut Vec<Abandoned>, i: usize) {
    abandoned.retain(|a| a.i != i);
    if !missing.iter().any(|m| m.i == i) {
        missing.push(Missing { i, tries: 0 });
    }
}

/// Что делает: ждёт ли пул `i` повторного чтения. Принимает: ждущие, индекс. Возвращает: true — в очереди. Ошибок нет.
pub fn waiting(missing: &[Missing], i: usize) -> bool {
    missing.iter().any(|m| m.i == i)
}

/// Что делает: пул в очереди повтора, событие (блок, logIndex) требует перечитывания — узел не спрашиваем, а отмечаем
/// позицию события учтённой: повтор прочитает пул не раньше synced_block (reload_many.rs at_fresh), и событие окажется
/// в прочитанном состоянии; более ранняя отметка не откатывается. Принимает: реестр, ссылку, блок, logIndex.
/// Ошибок нет (пула нет — ничего).
pub fn defer(reg: &Registry, r: &PoolRef, block: u64, index: u64) {
    reg.update(r, |e| {
        if !e.has_applied(block, index) {
            e.synced_block = block;
            e.synced_log = Some(index);
        }
    });
}
