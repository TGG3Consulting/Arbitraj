//! Файл: venues/bsc_dex/pools/impl_change.rs
//! Что делает: решение 628 (T628-02) — сообщение владельцу «реализация контракта площадки сменилась, площадка закрыта»:
//! сразу, как только сверка слота EIP-1967 её увидела, — при чтении слушаемого пула и при поиске пулов после
//! перезапуска. Одно на смену: повтор той же новой реализации не шлётся; после перезапуска, пока площадка закрыта, —
//! ещё одно. Вернулась ожидаемая реализация (settled) — отметка снята, следующая смена, даже на ту же, — снова
//! сообщение. Снимается, если новую не видели дольше feed.stale_after_ms: до того «прежняя» может быть ответом
//! отставшего узла, и чтения вперемежку с двух узлов повтора не дают. Закрывает площадку не этот файл, а отказ вызывающего.
//! Событие dex.implementation_changed уходит, пока его не выключили явно (notify/catalog.rs ON_BY_DEFAULT). Причина с
//! адресами и так пишется в журнал местом отказа (dex.pool, dex.index).
//! Кто вызывает: pools/pmm_attest.rs (LunarBase, ElfomoFi, BaiBai), pools/verify_woo.rs (WooFi).
//! От чего зависит: wallet/persist.rs (канал событий площадки), place_label.rs, families.rs (название).
//! Настройки: feed.stale_after_ms [площадка] — не задана: отметка не снимается.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alloy_primitives::Address;

use crate::gateway::events::MarketEvent;

use super::super::ctx::Ctx;
use super::super::place_label;
use super::super::wallet::persist;
use super::families;

/// Код события (notify/catalog.rs).
pub const CODE: &str = "dex.implementation_changed";

/// (площадка, прокси) → новая реализация, о которой уже сказано, и когда её видели в последний раз.
type Told = HashMap<(String, Address), (Address, Instant)>;

static TOLD: LazyLock<Mutex<Told>> = LazyLock::new(Default::default);

fn book() -> MutexGuard<'static, Told> {
    TOLD.lock().unwrap_or_else(|p| p.into_inner())
}

/// Сверка прошла: реализация ожидаемая — отметка о прежней смене снимается (см. шапку). Принимает: окружение, прокси.
/// Ошибок нет.
pub fn settled(ctx: &Ctx, proxy: Address) {
    let mut told = book();
    if told.is_empty() {
        return;
    }
    let key = (ctx.venue().0, proxy);
    let lag = ctx.int("feed.stale_after_ms").ok().map(Duration::from_millis);
    if told.get(&key).zip(lag).is_some_and(|((_, at), lag)| at.elapsed() > lag) {
        told.remove(&key);
    }
}

/// Что делает: сообщает о смене (см. шапку). Принимает: окружение, id DEX, прокси, реализацию в сети и ожидаемую.
/// Ошибок нет: у площадки ещё нет канала событий — отметки не ставится, скажет следующая сверка.
pub fn told(ctx: &Ctx, id: &str, proxy: Address, got: Address, want: Address) {
    let venue = ctx.venue();
    let Some(out) = persist::stats(&venue.0) else {
        return;
    };
    let key = (venue.0.clone(), proxy);
    let mut told = book();
    if let Some((_, at)) = told.get_mut(&key).filter(|(seen, _)| *seen == got) {
        *at = Instant::now();
        return;
    }
    told.insert(key, (got, Instant::now()));
    drop(told);
    let name = families::classify(ctx, id).map_or(id, |f| f.title);
    let text = format!(
        "{name} (DEX {id}), сеть {}: владелец контракта {proxy:#x} сменил реализацию {want:#x} на {got:#x}. Закрыто: \
         торговля через {name} в этой сети и размещение модуля для неё — бот не берёт её пулы, пока новую реализацию не \
         сверят и не впишут в настройки DEX (dex.pool_implementation, хеши рядом). Остальные DEX работают",
        place_label::network(ctx)
    );
    out.emit(MarketEvent::Notice { venue, code: CODE.to_string(), text });
}
