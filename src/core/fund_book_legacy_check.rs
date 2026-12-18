//! Файл: core/fund_book_legacy_check.rs
//! Что делает: решение 523 — проверка при старте записей книги из старого учёта kucoin_return_funding (импорт этого
//! запуска или уже сохранённые в базе книги прежним запуском). Сначала все они «не проверены» и не считаются чужими
//! для защиты (gateway/fund_book_legacy.rs) — фантом не блокирует выводы; затем фоном читается свободное на счёте
//! вывода площадки (account_balances, счёт с ролью ToTrading — у KuCoin main «Фонд (Funding)», как в
//! fund_book_restart.rs credit_covers) и записи принимаются по очереди, пока «свободно − своё других − резерв ≥ сумма».
//! Не покрыта или баланс не прочитан — журнал Warn и тревога fund.step_unknown; строка core_state не удаляется.
//! Кто вызывает: core/fund_book_flush.rs (start: hold, verify).
//! От чего зависит: gateway/fund_book_legacy.rs, gateway/contract.rs (account_balances, account_role), cash_return_hold.rs,
//! quote_unit.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::gateway::contract::AccountRole;
use crate::gateway::fund_book::Key;
use crate::gateway::fund_book_legacy as legacy;
use crate::storage::journal::Level;

use super::engine::Core;

/// Отметить старые записи «не проверены» (синхронно, до сделок). Принимает: ядро. Возвращает: их ключи. Ошибок нет:
/// книга недоступна — журнал Error, пусто.
pub async fn hold(core: &Core) -> Vec<Key> {
    match legacy::hold_legacy() {
        Ok(mut keys) => {
            keys.sort_by_key(|k| k.id());
            keys
        }
        Err(e) => {
            log(core, Level::Error, format!("старые записи учёта не отмечены: {e}")).await;
            Vec::new()
        }
    }
}

/// Проверка покрытия старых записей фактом. Принимает: ядро, ключи (по порядку). Ошибок нет: не покрыто — тревога.
pub async fn verify(core: Core, keys: Vec<Key>) {
    for k in keys {
        let why = match free_of(&core, &k).await {
            Err(e) => format!("баланс счёта вывода не прочитан: {e}"),
            Ok(free) => match legacy::admit(&k, free, reserved(&core, &k)) {
                Ok(None) => continue,
                Ok(Some(t)) => t,
                Err(e) => e,
            },
        };
        let text = format!(
            "Старая запись учёта kucoin_return_funding {} ({} {}): денег на счёте вывода нет — не учитывается в защите \
             чужих денег ({why})",
            k.relay,
            crate::notify::human::venue(&k.venue),
            k.ticker
        );
        log(&core, Level::Warn, text.clone()).await;
        core.inner.deps.notify("fund.step_unknown", Some(&k.venue), &text).await;
    }
}

/// Свободно на счёте вывода (роль ToTrading) по монете ключа. Ошибки: шлюз площадки, запрос баланса.
async fn free_of(core: &Core, k: &Key) -> Result<Decimal, String> {
    let gw = core.inner.deps.gw.get(&VenueId(k.venue.clone())).await.map_err(|e| e.message)?;
    let rows = gw.account_balances().await.map_err(|e| e.message)?;
    Ok(rows
        .iter()
        .filter(|r| r.error.is_none() && gw.account_role(&r.account) == AccountRole::ToTrading)
        .flat_map(|r| &r.balances)
        .filter(|b| b.asset == k.ticker)
        .map(|b| b.free)
        .sum())
}

/// Резерв возвратов других сделок (как credit_covers). Принимает: ядро, ключ. Возвращает: сумму.
fn reserved(core: &Core, k: &Key) -> Decimal {
    let venue = VenueId(k.venue.clone());
    if super::quote_unit::of(core, &venue) == k.ticker {
        super::cash_return_hold::held_except(core, &venue, None, Some(&k.relay)).amount
    } else {
        Decimal::ZERO
    }
}

async fn log(core: &Core, level: Level, text: String) {
    core.inner.deps.log(level, "core.fund_book", None, text, None).await;
}
