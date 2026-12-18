//! Файл: core/credit_park.rs
//! Что делает: решение 525 — поступления без доказанного хозяина не теряются и не засчитываются чужой сделке.
//! - Список ждущих хеш (State.parked): поступление с хешем, которое подходит к нескольким ожиданиям (по диапазону,
//!   credit_range.rs) или ни к одному, пока на кошельке есть ожидание без известного хеша или блокатор. Хозяин — только
//!   по точному хешу отправителя (Ticket::set_tx → set_tx/claim здесь), под одним замком, один раз.
//! - Срок: transfer.max_time_s (получатель и монета) от момента парковки (Instant). По сроку — один сторож на ядро
//!   (guard → sweep) выпускает поступление во «внешнее изменение баланса» отдельной задачей (tokio::spawn), путь
//!   сделки не ждёт. На кошельке не осталось ни ожиданий этой монеты, ни блокаторов — выпускает сразу.
//!   Паника сторожа — Error в журнал и перезапуск (credit_park_sweep.rs).
//! - Повтор (State.recent): ключ (хеш, logIndex), если индекс есть у обоих событий, иначе (хеш, количество, кошелёк);
//!   поступление в parked, recent или уже прикреплённое — повтор, без external. recent живёт до того же срока.
//! - Блокатор (Б1 критики): вывод с неизвестным диапазоном прихода, у которого нет ожидания (события получателя
//!   выключены, приход не посчитан), — пассивная запись (State.blockers). Он не меняет путь сделки (Ticket не
//!   выдаётся), а только делает приход на этот кошелёк этой монеты неоднозначным для зачисления по блокчейну.
//!   Держатель Block живёт в transfers.rs go и снимает запись при удалении.
//! - Drop Ticket (retire): прикреплённые чужие поступления — в parked; свои и засчитанное по блокчейну — в recent.
//!
//! Кто вызывает: credit_watch.rs (set_tx, Drop), credit_event.rs (park, seen, blockers), credit_chain.rs (blockers),
//! transfers.rs (block), credit_park_sweep.rs (сторож).
//! От чего зависит: credit_watch.rs (State, Expect), credit_cross.rs (on_tx), credit_event.rs (external), settings.
//! Настройки: transfer.max_time_s (получатель и монета); не задана — поступление не паркуется (как до решения 525).

use std::time::Duration;

use tokio::time::Instant;

use crate::core::types::{Asset, BalanceChange, DexAccountId, VenueId};
use crate::settings::read::At;

use super::credit_watch::{Expect, State, lock, norm, same_asset};
use super::engine::Core;

/// Поступление, ждущее хеш отправителя.
pub(super) struct Parked {
    pub(super) b: BalanceChange,
    /// Закрывает ли (transfer.credit_by_event на момент события).
    pub(super) close: bool,
    pub(super) until: Instant,
}

/// Вывод без ожидания: получатель, монета, кошелёк.
pub(super) struct Blocker {
    to: VenueId,
    asset: Asset,
    account: Option<DexAccountId>,
}

/// Держатель блокатора: удаление снимает запись.
pub struct Block {
    core: Core,
    id: u64,
}

impl Drop for Block {
    fn drop(&mut self) {
        lock(&self.core).blockers.remove(&self.id);
        kick(&self.core);
    }
}

/// Ставит блокатор (Б1). Принимает: ядро, получатель, монета, кошелёк DEX. Возвращает: держатель. Ошибок нет.
pub fn block(core: &Core, to: &VenueId, asset: &Asset, account: Option<DexAccountId>) -> Block {
    let mut st = lock(core);
    st.next += 1;
    let id = st.next;
    let b = Blocker {
        to: to.clone(),
        asset: asset.clone(),
        account,
    };
    st.blockers.insert(id, b);
    Block {
        core: core.clone(),
        id,
    }
}

/// Сколько блокаторов может принять поступление `b`. Ошибок нет.
pub(super) fn blockers(st: &State, b: &BalanceChange) -> usize {
    st.blockers
        .values()
        .filter(|x| x.to == b.venue && same_asset(&x.asset, &b.asset))
        .filter(|x| match (&x.account, &b.account) {
            (Some(a), Some(y)) => a == y,
            _ => true,
        })
        .count()
}

/// Пинок сторожа. Ошибок нет.
pub fn kick(core: &Core) {
    core.inner.credits.kick.notify_one();
}

/// Срок ожидания хеша: transfer.max_time_s получателя и монеты. Ошибка: текст — не задана.
pub(super) fn ttl(core: &Core, to: &VenueId, asset: &Asset) -> Result<Duration, String> {
    let coin = super::coin_key::scope_id(asset);
    let at = At {
        venue: Some(&to.0),
        coin: Some(&coin),
    };
    core.inner
        .deps
        .settings
        .integer("transfer.max_time_s", at)
        .map(Duration::from_secs)
        .map_err(|e| e.message)
}

/// Одно и то же поступление (Б3): площадка, кошелёк и хеш совпали; logIndex — если он есть у обоих, иначе
/// количество. Без хеша — не сравнимо (false). Ошибок нет.
pub fn same_event(a: &BalanceChange, b: &BalanceChange) -> bool {
    let hash = match (&a.tx_hash, &b.tx_hash) {
        (Some(x), Some(y)) => norm(x) == norm(y),
        _ => false,
    };
    hash && a.venue == b.venue
        && a.account == b.account
        && match (a.log_index, b.log_index) {
            (Some(i), Some(j)) => i == j,
            _ => a.delta == b.delta,
        }
}

/// Уже учтено: в parked, recent, среди прикреплённых или засчитанных по блокчейну. Ошибок нет.
pub(super) fn seen(st: &State, b: &BalanceChange) -> bool {
    st.parked.iter().any(|p| same_event(&p.b, b))
        || st.recent.iter().any(|(r, _)| same_event(r, b))
        || st.list.values().any(|e| {
            e.hits.iter().any(|(h, _)| same_event(h, b))
                || e.chain_hit.as_ref().is_some_and(|h| same_event(h, b))
        })
}

/// Кладёт поступление в parked. Принимает: состояние, событие, закрывает ли, срок. Ошибок нет.
pub(super) fn park(st: &mut State, b: &BalanceChange, close: bool, ttl: Duration) {
    st.parked.push(Parked {
        b: b.clone(),
        close,
        until: Instant::now() + ttl,
    });
}

/// set_tx ожидания `id`: чужие прикреплённые — в parked (срок не задан — возвращаются для external); затем ждущее с
/// этим хешем — к ожиданию (claim) и перепутанный вывод (credit_cross::on_tx). Возвращает: события для external и
/// итог перепутанного вывода для журнала. Ошибок нет.
pub(super) fn set_tx(
    st: &mut State,
    id: u64,
    foreign: Vec<(BalanceChange, bool)>,
    ttl: Option<Duration>,
) -> (Vec<BalanceChange>, Option<super::credit_cross::Report>) {
    let mut out = Vec::new();
    for (b, close) in foreign {
        match ttl {
            Some(t) => park(st, &b, close, t),
            None => out.push(b),
        }
    }
    claim(st, id);
    (out, super::credit_cross::on_tx(st, id))
}

/// Ждущие поступления, свои для ожидания `id` по хешу (Expect::ours) — прикрепляет и будит перевод. Ошибок нет.
pub(super) fn claim(st: &mut State, id: u64) {
    let Some(e) = st.list.get(&id) else { return };
    let mut mine = Vec::new();
    let mut i = 0;
    while i < st.parked.len() {
        let b = &st.parked[i].b;
        if b.tx_hash.is_some()
            && b.venue == e.to
            && same_asset(&e.asset, &b.asset)
            && e.same_wallet(b)
            && e.ours(b)
        {
            mine.push(st.parked.remove(i));
        } else {
            i += 1;
        }
    }
    if mine.is_empty() {
        return;
    }
    if let Some(e) = st.list.get_mut(&id) {
        for p in mine {
            e.hits.push((p.b, p.close));
        }
        e.wake.notify_one();
    }
}

/// Снятое ожидание: свои прикреплённые и засчитанное по блокчейну — в recent, чужие — в parked. Срок не задан —
/// как до решения 525 (ничего не хранится). Ошибок нет.
pub(super) fn retire(st: &mut State, mut e: Expect, ttl: Option<Duration>) {
    let Some(ttl) = ttl else { return };
    let until = Instant::now() + ttl;
    let hits = std::mem::take(&mut e.hits);
    for (b, close) in hits {
        let credited = e.chain_hit.as_ref().is_some_and(|h| same_event(h, &b));
        if credited || e.ours(&b) {
            st.recent.push((b, until));
        } else {
            st.parked.push(Parked { b, close, until });
        }
    }
    if let Some(b) = e.chain_hit.take() {
        st.recent.push((b, until));
    }
}
