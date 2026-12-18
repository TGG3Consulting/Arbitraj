//! Файл: core/credit_park_sweep.rs
//! Что делает: решение 525 — сторож поступлений, ждущих хеш отправителя (credit_park.rs): один на ядро; по сроку
//! (Instant от парковки, transfer.max_time_s) или когда на кошельке не осталось ни ожиданий этой монеты, ни
//! блокаторов, выпускает поступление во «внешнее изменение баланса» отдельной задачей (tokio::spawn) — путь сделки не
//! ждёт. Чистит recent; просроченная пара перепутанных выводов (credit_cross.rs) — тревога (ревью Р2). Будится пинком (credit_park::kick —
//! Notify хранит разрешение, гонки нет) или по ближайшему сроку. Паника — Error в журнал и перезапуск (guard).
//! Кто вызывает: engine.rs (guard при старте ядра).
//! От чего зависит: credit_watch.rs (State), credit_park.rs (blockers), credit_event.rs (external), deps.rs (журнал).
//! Настройки: нет (срок ставит credit_park.rs).

use tokio::time::Instant;

use crate::core::types::BalanceChange;
use crate::storage::journal::Level;

use super::credit_cross::Cross;
use super::credit_park::blockers;
use super::credit_watch::{State, lock, same_asset};
use super::engine::Core;

/// Сторож с перезапуском: задача sweep упала (паника) — Error в журнал и снова. Ошибок нет.
pub(in crate::core) async fn guard(core: Core) {
    loop {
        let h = tokio::spawn(sweep(core.clone()));
        match h.await {
            Ok(()) => return,
            Err(e) => {
                let text = format!("сторож поступлений, ждущих хеш, упал ({e}) — перезапуск");
                core.inner
                    .deps
                    .log(Level::Error, "core.credit_event", None, text, None)
                    .await;
            }
        }
    }
}

/// Цикл сторожа: просроченные и осиротевшие поступления — во «внешнее изменение» (каждое — своей задачей). Ошибок нет.
async fn sweep(core: Core) {
    loop {
        let (due, next, lost) = take(&mut lock(&core), Instant::now());
        // Ревью Р2: срок пары перепутанных выводов вышел — тревога, не молча.
        for c in lost {
            tokio::spawn(super::credit_cross_report::report(
                core.clone(),
                c.expired(),
            ));
        }
        for b in due {
            let c = core.clone();
            tokio::spawn(async move { super::credit_event::external(&c, &b).await });
        }
        let kicked = core.inner.credits.kick.notified();
        match next {
            Some(t) => tokio::select! {
                _ = tokio::time::sleep_until(t) => {}
                _ = kicked => {}
            },
            None => kicked.await,
        }
    }
}

/// Вынимает просроченные (и без единого ожидания или блокатора этой монеты на кошельке) записи; чистит recent и
/// просроченные перепутанные выводы. Возвращает: что выпустить и ближайший срок. Ошибок нет.
fn take(st: &mut State, now: Instant) -> (Vec<BalanceChange>, Option<Instant>, Vec<Cross>) {
    st.recent.retain(|(_, u)| *u > now);
    st.settled.retain(|(_, u)| *u > now);
    let (live, lost): (Vec<Cross>, Vec<Cross>) = std::mem::take(&mut st.crosses)
        .into_iter()
        .partition(|c| c.until > now);
    st.crosses = live;
    let all = std::mem::take(&mut st.parked);
    let mut due = Vec::new();
    for p in all {
        let open =
            st.list.values().any(|e| {
                e.to == p.b.venue && same_asset(&e.asset, &p.b.asset) && e.same_wallet(&p.b)
            }) || blockers(st, &p.b) > 0;
        if p.until <= now || !open {
            st.recent.push((p.b.clone(), p.until.max(now)));
            due.push(p.b);
        } else {
            st.parked.push(p);
        }
    }
    let next = st
        .parked
        .iter()
        .map(|p| p.until)
        .chain(st.recent.iter().map(|(_, u)| *u))
        .chain(st.crosses.iter().map(|c| c.until))
        .min();
    (due, next, lost)
}
