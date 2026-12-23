//! Файл: core/cash_return/failed.rs
//! Что делает: сообщение о несостоявшемся перегоне USDT — журнал и событие usdt.relay_failed (вынесено из cash_return.rs).
//! Решение 611: вывод мог уйти (cash_return_state/doubt.rs maybe) — «проверьте на X и Y», кнопки перевода нет; точно не
//! уходил — «деньги остались на X» и готовый перегон с теми же откуда / куда / сколько (решение 408).
//! Кто вызывает: core/cash_return.rs (relay), core/cash_transfer/record.rs (база не приняла запись).
//! От чего зависит: deps.rs (журнал, уведомления), notify/human.rs, notify/acts.rs, trade_ops.rs (вид площадки).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::cash_return_state::doubt;
use crate::core::engine::Core;
use crate::core::op_error::OpError;
use crate::core::types::{DexAccountId, VenueId};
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

/// Извещает о сбое перегона. Принимает: ядро, ID, (откуда, куда), счёт DEX, сумму, ошибку. Ошибок нет.
pub async fn tell(core: &Core, id: &str, (from, to): (&VenueId, &VenueId), acc: Option<&DexAccountId>, amount: Decimal, e: &OpError) {
    let deps = &core.inner.deps;
    let (todo, maybe) = (todo(from, to, e), doubt::maybe(e));
    let text = format!("Перегон USDT {amount}: {} → {} не состоялся: {e}. {todo}", from.0, to.0);
    deps.log(Level::Error, "core.usdt_return", Some(&from.0), &text, None).await;
    // Решение 108: раньше — только журнал; деньги молча оставались не на той площадке. Решение 164: текст Telegram.
    let head = if maybe { "Перегон USDT: исход неизвестен" } else { "Перегон USDT не состоялся" };
    let tg = hu::Msg::new(hu::STOP, head)
        .line(format!("{} {}", hu::usd(amount), hu::route(&from.0, &to.0)))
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
    let acts = if maybe { vec![] } else { vec![again()] };
    deps.notify_acts("usdt.relay_failed", Some(&from.0), &tg, acts).await;
}
