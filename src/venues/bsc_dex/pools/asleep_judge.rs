//! Файл: venues/bsc_dex/pools/asleep_judge.rs
//! Что делает: решение 694 — кого из спящих пулов рынка будить, по памяти, без запросов к узлу:
//! - look — сразу после чтения каждым блоком (per_block.rs): пул прочитан целиком на этом блоке и уже глубокий — назван
//!   (universe_risen.rs), дальше его ведёт пересмотр пачки (depth_review.rs);
//! - at_head, sure — части пересмотра: нужно ли первое чтение и глубок ли пул наверняка.
//!
//! Перед каждым вердиктом — уступка исполнителю: глубина и отбор пары считаются подряд, а сессия держит события пачки.
//! Кто вызывает: pools/session.rs (look), pools/depth_review.rs (at_head, sure). От чего зависит: pools/{depth, registry,
//! universe_risen}.rs, node/heads.rs. Настройки: через depth.rs.

use tokio::task::yield_now;

use crate::core::types::PoolRef;

use super::admit::Members;
use super::depth;
use super::listen::Pools;

/// Спящие, прочитанные целиком на блоке `at` и уже глубокие, — на пробуждение. У вселенной — ничего. Ошибок нет.
pub async fn look(p: &Pools, m: &Members, at: u64) {
    if p.ctx.universe {
        return;
    }
    let mut up = Vec::new();
    for (i, (f, _)) in m.pools.iter().enumerate() {
        let r = &f.reference;
        let read = !m.deep.get(i).copied().unwrap_or(true)
            && p.reg.entry(r).is_some_and(|e| e.valid && e.asleep && e.synced_block == at);
        if read && deep(p, r).await {
            up.push(r.clone());
        }
    }
    let risen = p.reg.depth().held().risen();
    risen.add(up);
    risen.announce();
}

/// Память пула — на последней голове целиком: чтение «не раньше неё» (reload_many.rs at_fresh) дало бы то же. Ошибок нет.
pub(super) fn at_head(p: &Pools, r: &PoolRef) -> bool {
    let e = p.reg.entry(r).filter(|e| e.valid && e.synced_log.is_none());
    e.zip(p.heads.latest()).is_some_and(|(e, h)| e.synced_block >= h.number)
}

/// Кто из пулов пачки `idx` глубок наверняка: «глубину не посчитать» здесь не будит. Ошибок нет.
pub(super) async fn sure(p: &Pools, m: &Members, idx: Vec<usize>) -> Vec<usize> {
    let mut out = Vec::with_capacity(idx.len());
    for i in idx {
        if deep(p, &m.pools[i].0.reference).await {
            out.push(i);
        }
    }
    out
}

/// Вердикт depth.rs judge после уступки исполнителю; не посчитать — нет. Ошибок нет.
async fn deep(p: &Pools, r: &PoolRef) -> bool {
    yield_now().await;
    depth::judge(p, r).await == Ok(true)
}
