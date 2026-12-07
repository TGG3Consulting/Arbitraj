//! Файл: venues/bsc_dex/pools/ladder_wake.rs
//! Что делает: аудит pools g–o, п. 6 — лесенки цен пула (dex.pmm_ladder_usd) не зависят от порядка загрузки. Лесенка
//! пары со встречным токеном X ≠ расчётной монеты строится по курсу «X — расчётная монета» (ladder_counter.rs amounts,
//! решение 306); если пул курса ещё не прочитан, лесенка пустая и раньше ждала события СВОЕГО пула (у тихого пула —
//! долго). Теперь amounts отмечает «ждёт курса» (note: площадка, DEX, X), а задача run на сигнал «пул готов»
//! (progress.rs pool_ready) смотрит ждущих: появился новый достоверный неспящий пул курса «X — расчётная монета», которого
//! не было при прошлой попытке, — пулы этой DEX с X в паре перечитываются на последнем блоке (load::refresh →
//! reload::put_emit, тем же путём, что чтение каждым блоком). Лесенка построилась — amounts снимает отметку. Повтор
//! только при смене набора пулов курса — без перечитывания на каждом «пул готов». Базовое поведение, без настройки.
//! Кто вызывает: pools/ladder_counter.rs (note — в amounts), pools/market.rs (run — задача подписки).
//! От чего зависит: listen.rs (Pools), progress.rs (ready), registry.rs, load.rs (refresh), reload.rs (put_emit),
//! tokens.rs (расчётная монета), node/heads.rs (последний блок).
//! Настройки: нет (dex.pmm_ladder_usd, dex.pmm_ladder_counter — у ladder_counter.rs).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use alloy_primitives::Address;

use crate::core::types::PoolRef;
use crate::storage::journal::Level;

use super::listen::{End, Pools};
use super::{load, reload};

/// (площадка, id DEX, встречный X) → пулы курса «X — расчётная» прошлой попытки (неспящие; достоверные или на миг
/// недостоверные из прошлого набора).
type Waits = HashMap<(&'static str, String, Address), HashSet<PoolRef>>;

/// Ждущие курса лесенки (за время работы процесса).
static WAIT: Mutex<Option<Waits>> = Mutex::new(None);

/// Отметка итога лесенки (зовёт ladder_counter.rs amounts). Принимает: площадку, id DEX, встречный токен, есть ли
/// курс. Возвращает: ничего; нет курса — «ждёт», есть — отметка снята. Ошибок нет.
pub fn note(venue: &'static str, id: &str, quote: Address, have: bool) {
    let mut g = WAIT.lock().unwrap_or_else(|p| p.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    let key = (venue, id.to_string(), quote);
    if have {
        map.remove(&key);
    } else {
        map.entry(key).or_default();
    }
}

/// Задача подписки: на каждый «пул готов» — проход по ждущим (pass). Выход — ядро закрыло канал. Ошибок нет.
pub async fn run(p: Pools) {
    loop {
        let wake = p.signals.ready.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();
        if pass(&p).await.is_err() {
            return;
        }
        wake.await;
    }
}

/// Ждущие этой площадки, у которых появился новый достоверный неспящий пул курса. Принимает: окружение пачки,
/// расчётную монету. Возвращает: (id DEX, X). Отметка «пробовали с этими пулами» обновляется. Открыта для теста на
/// записи (tests/bsc_dex_ladder_counter_306.rs). Ошибок нет.
pub fn due(p: &Pools, settle: Address) -> Vec<(String, Address)> {
    let venue = p.ctx.place.id;
    let mut g = WAIT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(map) = g.as_mut() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ((v, id, quote), seen) in map.iter_mut() {
        if *v != venue {
            continue;
        }
        let now: HashSet<PoolRef> = p
            .reg
            .pair_arcs(*quote, settle)
            .into_iter()
            // Задача settle-base-quoter2: пул курса, на миг недостоверный («в обновлении», перечитывание — с ee7cc69ea на
            // возврат достоверности подаётся «пул готов»), остаётся в наборе: раньше он выпадал и при возврате считался
            // «новым» — пулы DEX с X перечитывались с узла на каждое такое мерцание. Уснувший пул из набора выходит
            // (проснулся — пора, как раньше), новый достоверный — пора.
            .filter(|e| !e.asleep && (e.valid || seen.contains(&e.pool.reference)))
            .map(|e| e.pool.reference.clone())
            .collect();
        if now.iter().any(|r| !seen.contains(r)) {
            out.push((id.clone(), *quote));
        }
        *seen = now;
    }
    out
}

/// Один проход: пулы DEX с X в паре, чья лесенка ждала курса, — перечитать на последнем блоке. Ошибки: End — ядро
/// закрыло канал (put_emit); сбой чтения пула — запись в журнал, пул остаётся прежним (его чтение повторит событие).
async fn pass(p: &Pools) -> Result<(), End> {
    let Ok(settle) = p.tokens.usdt(&p.ctx) else {
        return Ok(());
    };
    let list = due(p, settle);
    if list.is_empty() {
        return Ok(());
    }
    let Some(head) = p.heads.latest() else {
        return Ok(());
    };
    for (id, quote) in list {
        let pools: Vec<_> = p
            .reg
            .snapshot()
            .into_iter()
            .filter(|e| e.family.id == id && (e.pool.token0 == quote || e.pool.token1 == quote))
            .collect();
        for e in pools {
            match load::refresh(&p.ctx, &p.tokens, &p.reg, &e, head.number).await {
                Ok(x) => reload::put_emit(p, x, false).await?,
                Err(why) => {
                    let msg = format!(
                        "{} {}: пул курса {quote:#x} — расчётная монета стал достоверным, перечитать пул для лесенки \
                         не удалось: {}",
                        e.family.title, e.ticker, why.message
                    );
                    p.ctx.log(Level::Warn, "dex.pool", msg, None).await;
                }
            }
        }
    }
    Ok(())
}
