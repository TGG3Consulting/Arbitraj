//! Файл: core/cash_return/failed.rs
//! Что делает: сообщение о несостоявшемся перегоне USDT — журнал и событие usdt.relay_failed (вынесено из cash_return.rs).
//! Решение 611: вывод мог уйти (cash_return_state/doubt.rs maybe) — «проверьте на X и Y», кнопки перевода нет; точно не
//! уходил — «деньги остались на X» и готовый перегон с теми же откуда / куда / сколько (решение 408). У перегона СДЕЛКИ
//! перевода вне её записи нет: кнопка «Перегнать» её записи «USDT не вернулись» (ядро проверит «мог уйти» по записи).
//! Кто вызывает: core/cash_return.rs (relay), core/cash_transfer/record.rs (база не приняла запись).
//! От чего зависит: deps.rs (журнал, уведомления), notify/human.rs, notify/acts.rs, trade_ops.rs (вид площадки).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::cash_return_state::doubt;
use crate::core::engine::{Core, lk};
use crate::core::op_error::OpError;
use crate::core::types::{DexAccountId, ManualRecord, RecordKind, VenueId};
use crate::notify::acts::{Act, act};
use crate::notify::human as hu;
use crate::storage::journal::Level;

/// Что делать человеку после ошибки перегона. Принимает: откуда, куда, ошибку. Ошибок нет.
pub fn todo(from: &VenueId, to: &VenueId, e: &OpError) -> String {
    let (a, b) = (hu::venue(&from.0), hu::venue(&to.0));
    if doubt::maybe(e) {
        format!("вывод мог уйти — проверьте на {a} и {b}, второй раз не переводите вслепую")
    } else {
        format!("деньги остались на {a} — перегнать вручную")
    }
}

/// «Перегнать» записи «USDT не вернулись» сделки этого перегона — та же кнопка, что у записи (press_record.rs). Принимает:
/// ядро, ID перегона, площадку части. Возвращает: кнопку или None (сделка не нашлась). Ошибок нет.
pub fn deal_button(core: &Core, relay: &str, from: &VenueId) -> Option<Act> {
    let id = crate::core::cash_return_hold::owner_of(core, relay)?;
    let deals = lk(&core.inner.deals);
    let part = crate::core::cash_return_parts::key(deals.get(&id)?, crate::core::relay_owner::spot(&id, relay, from));
    let key = ManualRecord::key_of(RecordKind::UsdtReturn, &part);
    Some(act("Перегнать", format!("usdt_retry:{key}")))
}

/// Извещает о сбое перегона. Принимает: ядро, ID, (откуда, куда), счёт DEX, (сумму, перегон ли сделки, валюту части), ошибку. Ошибок нет.
pub async fn tell(
    core: &Core,
    id: &str,
    (from, to): (&VenueId, &VenueId),
    acc: Option<&DexAccountId>,
    (amount, deal, cur): (Decimal, bool, Option<&str>),
    e: &OpError,
) {
    let deps = &core.inner.deps;
    let maybe = doubt::maybe(e);
    let todo = if !maybe && e.message.starts_with(crate::core::cash_return::LITTLE) {
        format!("деньги остались на {} — {}", hu::venue(&from.0), crate::core::cash_return::TOGETHER)
    } else if deal && !maybe {
        let at = hu::venue(&from.0);
        format!("деньги остались на {at}; запись «USDT не вернулись» («Ручное управление») — кнопка «Перегнать»")
    } else {
        todo(from, to, e)
    };
    let name = cur.unwrap_or("USDT");
    let text = format!("Перегон {name} {amount}: {} → {} не состоялся: {e}. {todo}", from.0, to.0);
    deps.log(Level::Error, "core.usdt_return", Some(&from.0), &text, None).await;
    // Решение 108: раньше — только журнал; деньги молча оставались не на той площадке. Решение 164: текст Telegram.
    let head = if maybe { format!("Перегон {name}: исход неизвестен") } else { format!("Перегон {name} не состоялся") };
    let tg = hu::Msg::new(hu::STOP, head)
        .line(format!("{} {}", hu::amount(amount, name), hu::route(&from.0, &to.0)))
        .reason(&e.to_string())
        .todo(todo)
        .id(id)
        .render();
    // Решение 408: готовый перегон (e:tu — сводка ядра и «Да/Отмена»). Кошелёк (решение 132) — у той стороны, что DEX.
    let w = acc.map(|a| a.0.as_str());
    let dex = |v: &VenueId| crate::core::trade_ops::kind(core, v) == Ok(crate::gateway::contract::VenueKind::Dex);
    let key = |v: &VenueId| crate::notify::acts::end_key(&v.0, w.filter(|_| dex(v)));
    let sum = amount.normalize().to_string();
    let again = || crate::notify::acts::e::transfer(&key(from), &key(to), &sum, &format!("Перегнать {sum} USDT снова"));
    let acts = match (maybe, deal) {
        (true, _) => vec![],
        (false, true) => deal_button(core, id, from).into_iter().collect(),
        (false, false) => vec![again()],
    };
    deps.notify_acts("usdt.relay_failed", Some(&from.0), &tg, acts).await;
}
