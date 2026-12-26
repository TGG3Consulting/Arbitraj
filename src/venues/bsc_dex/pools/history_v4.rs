//! Файл: venues/bsc_dex/pools/history_v4.rs
//! Что делает: фоновая загрузка истории пулов V4 (Infinity CL, Infinity Bin, Uniswap V4) — подписка на рынок V2/V3
//! её не ждёт. По каждому включённому виду V4: память (если история уже есть) → SQLite (history_store.rs) →
//! иначе от блока развёртывания менеджера (deploy_block.rs); затем новые блоки кусками dex.logs_block_batch до
//! текущего блока сети. После каждого куска найденное сохраняется в SQLite; к подписке (attach.rs) найденное
//! подключается раз в dex.scan_progress_s (вместе со строкой хода) и в конце чтения — пулы V4 слушаются по мере
//! нахождения, без перезапуска слушателей V2/V3 и без подписки на каждый кусок.
//! Догнала сеть — история помечается «догнала»: дальше новые пулы V4 приходят событиями Initialize (created.rs).
//! Выключатель dex.history_scan проверяется до поиска блока развёртывания (решение 121, C1): выключено — подключается
//! только известное из памяти и SQLite, к узлу за старым состоянием бот не идёт.
//! Кто вызывает: pools/market.rs (задача подписки на рынок; при новой подписке прерывается — память и SQLite
//! остаются согласованными: блок сдвигается только после записи куска).
//! От чего зависит: ctx.rs, node/rpc.rs, discover.rs, history_ekubo.rs (V4 и Ekubo), history_start.rs, history_store.rs, scan.rs,
//! attach.rs, created.rs (Watch), families.rs.
//! Решение 454: так же — история пулов Ekubo (PoolInitialized ядра dex.ekubo_core; разбор и правила ключа —
//! history_ekubo.rs): пулы без регистрации в PoolKeyIndex находятся и подключаются.
//! Необязательна (решение 58): пулы V4 и Infinity приходят из справочника индексатора с проверкой ключа у менеджера
//! или PositionManager; история нужна только для пулов Uniswap V4 без позиций через PositionManager.
//! Настройки: dex.pool_enabled, dex.pool_manager [DEX V4], dex.ekubo_core [DEX Ekubo]; dex.logs_block_batch,
//! dex.scan_progress_s, dex.pools_per_sub, dex.history_from_block [DEX], dex.history_scan (пауза из интерфейса — history_gate.rs) [bsc_dex].
//!
//! eth_blockNumber, eth_getLogs — https://github.com/ethereum/execution-apis/tree/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth ;
//! Initialize — единственный источник списка пулов V4 (research/flow/bsc_v4.md, раздел 3).

use alloy_primitives::U64;
use futures_util::future::join_all;
use serde_json::json;

use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::check::recheck::Recheck;
use super::super::node::rpc;
use super::attach::attach;
use super::created::Watch;
use super::discover::{self, Found, Scanned, against};
use super::families::{self, Family};
use super::history_start::{first, start};
use super::listen::Pools;
use super::{history_ekubo, history_gate, history_store, scan};

/// Загрузка всех включённых видов V4 параллельно. Ошибка вида — в журнал (остальные виды грузятся).
/// Аудит pools g–o, п. 9: «новые пулы» циклам крючков и сверки (check/recheck.rs) — после КАЖДОГО подключения у
/// каждого вида (connect), а не после join_all: вид, ждущий паузы dex.history_scan без срока (history_gate.rs), раньше
/// задерживал «новые пулы» всех видов. До проверки пул с крючком B/C не торгуется. Ошибок нет.
pub async fn run(p: Pools, scanned: Scanned, watches: Vec<Watch>, wake: Recheck) {
    let mut jobs = Vec::new();
    // Решение 454: и Ekubo — история PoolInitialized ядра (history_ekubo.rs).
    let all = families::all(&p.ctx);
    for f in all.into_iter().filter(|f| history_ekubo::has_history(f)) {
        if discover::enabled(&p.ctx, f).await {
            jobs.push(family(&p, f, &scanned, &watches, &wake));
        }
    }
    for (f, r) in join_all(jobs).await {
        if let Err(e) = r {
            let msg = format!("{}: история пулов: {}", f.title, e.message);
            p.ctx.log(Level::Error, "dex.scan", msg, None).await;
        }
    }
}

/// Один вид пула: стартовая точка, подключение уже известного, дочитывание до сети.
/// Возвращает: (вид, итог). Ошибки: NotConfigured (адрес менеджера, настройки чтения), узел, SQLite.
async fn family(
    p: &Pools,
    f: &'static Family,
    scanned: &Scanned,
    watches: &[Watch],
    wake: &Recheck,
) -> (&'static Family, GatewayResult<usize>) {
    let w = Wake { watches, wake };
    (f, load(p, f, scanned, &w).await)
}

/// Куда подключать найденное: наблюдатели подписки и «новые пулы» проверкам (аудит pools g–o, п. 9).
struct Wake<'a> {
    watches: &'a [Watch],
    wake: &'a Recheck,
}

/// Тело family. Возвращает: сколько пулов подключено. Ошибки: как у family.
async fn load(
    p: &Pools,
    f: &'static Family,
    scanned: &Scanned,
    watches: &Wake<'_>,
) -> GatewayResult<usize> {
    let ctx = &p.ctx;
    let manager = history_ekubo::source(ctx, f)?;
    let what = format!("{}: история Initialize", f.title);
    // Решение 121 (C1): сначала только известное (память, SQLite) — без узла; выключатель dex.history_scan
    // проверяется ДО поиска блока развёртывания (иначе при «нет» бот всё равно шёл за старым состоянием eth_getCode).
    let (saved, known) = start(p, f, manager, scanned).await?;
    let mut attached = connect(p, watches, &known).await?;
    if !history_gate::allowed(ctx, f.id, &what).await {
        return Ok(attached);
    }
    let mut next = match saved {
        Some(n) => n,
        None => first(p, f, manager, scanned).await?,
    };
    let topics = json!([history_ekubo::topic(f)]);
    let batch = scan::batch_size(ctx)?;
    loop {
        let head: U64 = rpc::call(ctx, "eth_blockNumber", json!([])).await?;
        let head: u64 = head.to();
        if next > head {
            if let Some(h) = scanned.inner.lock().await.get_mut(f.id) {
                h.caught_up = h.manager == manager;
            }
            return Ok(attached);
        }
        let mut prog = scan::Progress::new(ctx, &what, next, head)?;
        let mut events = 0;
        // Найденные пулы копятся и подключаются раз в dex.scan_progress_s (вместе со строкой хода) и в конце чтения:
        // каждое подключение — подписка на узле (платное сообщение), а история находит пулы почти в каждом куске.
        let mut pending: Vec<Found> = Vec::new();
        while next <= head {
            // Вид выключили на лету — чтение останавливается на следующем куске (место чтения сохранено в SQLite).
            if !history_gate::allowed(ctx, f.id, &what).await {
                return Ok(attached + connect(p, watches, &pending).await?);
            }
            if !discover::enabled(ctx, f).await {
                let msg = format!("{what}: вид пула выключен — чтение остановлено на блоке {next}");
                ctx.log(Level::Info, "dex.scan", msg, None).await;
                return Ok(attached + connect(p, watches, &pending).await?);
            }
            let end = head.min(next.saturating_add(batch - 1));
            let logs = scan::one(ctx, manager, &topics, next, end, &what).await?;
            let found = history_ekubo::parse_all(ctx, f, &logs)?;
            // Решение 687, дополнение: пустой кусок пишется вместе со строкой хода и в конце, а не каждый — у 64 блоков в куске это
            // десятки тысяч записей SQLite подряд. После остановки прочитанное с последней записи читается заново.
            if (!logs.is_empty() || prog.due(end) || end == head)
                && let Err(e) = history_store::save(ctx, f, manager, &logs, end).await
            {
                ctx.log(Level::Error, "dex.scan", e.message, None).await;
            }
            {
                let mut m = scanned.inner.lock().await;
                let Some(h) = m.get_mut(f.id).filter(|h| h.manager == manager) else {
                    return Ok(attached);
                };
                h.pools.extend(found.iter().cloned());
                h.last = end;
            }
            pending.extend(found);
            events += logs.len();
            next = end + 1;
            if prog.due(end) {
                let n = connect(p, watches, &std::mem::take(&mut pending)).await?;
                attached += n;
                prog.attached += n;
            }
            prog.step(ctx, end, events).await;
        }
        let n = connect(p, watches, &pending).await?;
        attached += n;
        prog.attached += n;
        prog.finish(ctx, events).await;
    }
}

/// Подключает пулы к каждому наблюдателю (USDT и промежуточные монеты) по его встречному токену; подключён хоть один —
/// сразу «новые пулы» проверкам (аудит pools g–o, п. 9: по каждому виду и каждому подключению).
/// Возвращает: сколько подключено. Ошибки: NotConfigured (dex.pools_per_sub).
async fn connect(p: &Pools, w: &Wake<'_>, pools: &[Found]) -> GatewayResult<usize> {
    let mut n = 0;
    for watch in w.watches {
        let mine: Vec<Found> = pools
            .iter()
            .filter_map(|x| against(x, watch.usdt))
            .collect();
        n += attach(p, watch, mine, false).await?;
    }
    if n > 0 {
        w.wake.new_pools();
    }
    Ok(n)
}
