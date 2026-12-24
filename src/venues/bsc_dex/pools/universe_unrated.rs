//! Файл: venues/bsc_dex/pools/universe_unrated.rs
//! Что делает: решение 616 (суд 24.12) — старый пул, найденный обходом, отличается в базе «не оценён» от «оценён и мелкий»:
//! - add: обход пишет найденное в uni_wait (не оценён) и uni_sleep (разбудит событие) ДО сдвига места обхода;
//! - rate: предотбор куска (universe_screen.rs) и запись итога; оценённый (прошёл или мельче порога) из uni_wait снят, пул
//!   без курса остаётся — до следующего старта;
//! - run: ветвь службы — после прохода волн (курсы хабов известны) не оценённые из базы идут пачками в канал найденного, то
//!   есть в тот же предотбор: темп dex_dex.universe_rps, уступка сделке и проверкам рынка — его же; потом пустой кусок
//!   (повторная оценка оставшихся без курса — universe_live.rs). Раз на запуск службы и при новом якоре или курсе хаба;
//!   стоящий в очереди предотбора второй раз не ставится (universe_queue.rs).
//!
//! Схема базы не меняется: uni_wait — ещё один вид записей uni_state.
//! Кто вызывает: pools/universe_import.rs (add), pools/universe_live.rs (rate), pools/universe.rs (run); tests/universe_old_616.rs.
//! От чего зависит: ctx.rs, parts_universe.rs (Universe), storage/universe_db.rs, pools/{universe_queue, universe_screen,
//! universe_store}.rs.
//! Настройки: через universe_screen.rs — dex.min_pool_liquidity_usd [площадка DEX].

use std::convert::Infallible;

use alloy_primitives::Address;
use tokio::sync::mpsc;

use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::universe::KIND;
use super::universe_screen::{self, Verdict};
use super::universe_store::{self as store, SRC_IMPORT, UniPool, db, internal};

/// Вид записи «найден обходом, предотбор не прошёл и не отсеял» (id — UniPool::key, значение — запись пула).
const WAIT: &str = "uni_wait";

/// Запоминает найденное обходом (см. шапку). Ошибки: Internal — база (место обхода не сдвигать).
pub async fn add(ctx: &Ctx, pools: &[UniPool]) -> GatewayResult<()> {
    let body = |p: &UniPool| -> GatewayResult<(String, String)> {
        Ok((p.key(), serde_json::to_string(p).map_err(|e| internal(ctx, WAIT, e))?))
    };
    let rows = pools.iter().map(body).collect::<GatewayResult<Vec<_>>>()?;
    db(ctx)?.save_many(ctx.place.id, WAIT, rows).await.map_err(|e| internal(ctx, WAIT, e))?;
    store::set_sleep(ctx, pools).await
}

/// Следующие не оценённые после ключа `after`, не больше `n`: последний ключ (None — конец) и пулы. Неразбираемая запись
/// пропускается с записью в журнал. Ошибки: Internal — база.
pub async fn page(ctx: &Ctx, after: &str, n: usize) -> GatewayResult<(Option<String>, Vec<UniPool>)> {
    let rows = db(ctx)?.page(ctx.place.id, WAIT, after, n).await.map_err(|e| internal(ctx, WAIT, e))?;
    let last = rows.last().map(|x| x.0.clone());
    let mut out = Vec::with_capacity(rows.len());
    for (k, b) in rows {
        match serde_json::from_str(&b) {
            Ok(p) => out.push(p),
            Err(e) => ctx.log(Level::Warn, KIND, internal(ctx, &k, e).message, None).await,
        }
    }
    Ok((last, out))
}

/// Предотбор куска и запись итога (см. шапку). Принимает: окружение служб, вселенную, Multicall3 и размер пачки, пулы.
/// Возвращает: итог предотбора. Ошибки: NotConfigured (dex.min_pool_liquidity_usd), узел — в базе всё как было.
pub async fn rate(ctx: &Ctx, u: &Universe, (mc, batch): (Address, usize), list: Vec<UniPool>) -> GatewayResult<Verdict> {
    let v = universe_screen::screen(ctx, mc, batch, (&u.tokens, &u.reg), &u.prices, list).await?;
    let on = v.on.iter().filter_map(|(x, _)| Some((x.key(), serde_json::to_string(x).ok()?))).collect();
    // Этап 2в: спящие — по адресу (PoolId) для пробуждения событием добавления ликвидности (universe_wake.rs);
    // прошедшие предотбор из спящих снимаются (пары многотокенного пула делят адрес — снимаются вместе).
    let woke: Vec<String> = v.on.iter().map(|(x, _)| x.sleep_key()).collect();
    let mut kept = true;
    for r in [store::set_on(ctx, on).await, store::set_sleep(ctx, &v.sleepers).await, store::clear_sleep(ctx, woke).await] {
        if let Err(e) = r {
            ctx.log(Level::Warn, KIND, e.message, None).await;
            kept = false;
        }
    }
    let rated = v.on.iter().map(|x| &x.0).chain(&v.sleepers).filter(|x| x.source == SRC_IMPORT);
    let keys: Vec<String> = rated.map(UniPool::key).collect();
    if kept && !keys.is_empty() {
        let gone = db(ctx)?.delete_many(ctx.place.id, WAIT, keys).await;
        if let Err(e) = gone.map_err(|e| internal(ctx, WAIT, e)) {
            ctx.log(Level::Warn, KIND, e.message, None).await;
        }
    }
    Ok(v)
}

/// Ветвь службы (см. шапку). Принимает: окружение служб, вселенную, канал найденного, размер пачки. Не кончается;
/// ошибок нет.
pub async fn run(ctx: &Ctx, u: &Universe, tx: &mpsc::Sender<Vec<UniPool>>, batch: usize) -> Infallible {
    loop {
        let stamp = u.unrated.due(ctx, u).await;
        match all(ctx, u, tx, batch).await {
            Ok(_) => u.unrated.read(stamp),
            Err(e) => ctx.log(Level::Warn, KIND, e.message, None).await,
        }
    }
}

/// Все не оценённые из базы, кроме стоящих в очереди, — в канал найденного, потом пустой кусок. Возвращает: сколько
/// отдано. Ошибки: Internal — база (перечитается после следующего прохода волн).
pub async fn all(ctx: &Ctx, u: &Universe, tx: &mpsc::Sender<Vec<UniPool>>, batch: usize) -> GatewayResult<usize> {
    let (mut after, mut sent) = (String::new(), 0);
    while let (Some(last), rows) = page(ctx, &after, batch.max(1)).await? {
        after = last;
        let rows = u.unrated.enter(rows);
        sent += rows.len();
        if !rows.is_empty() {
            let _ = tx.send(rows).await;
        }
    }
    if sent > 0 {
        let _turn = u.turn.lock().await;
        let _ = tx.send(Vec::new()).await;
        let msg = format!("вселенная DEX ↔ DEX: не оценённых старых пулов из базы — {sent}, отданы предотбору");
        ctx.log(Level::Info, KIND, msg, None).await;
    }
    Ok(sent)
}
