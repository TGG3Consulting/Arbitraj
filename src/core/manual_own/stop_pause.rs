//! Файл: core/manual_own/stop_pause.rs
//! Что делает: решение 621 — перевод, которого перестали ждать, больше не держит паузу площадки «запись депозита не
//! разобрана» (решение 562): он был последним — пауза снята, журнал и Telegram, как при обычном самоснятии.
//! Кто вызывает: stop_wait.rs (check). От чего зависит: deposit_unread_open.rs (credited), risk.rs (publish), notify. Настроек нет.

use crate::core::cash_transfer::row::venue;
use crate::core::deposit_unread_open::{Lift, credited};
use crate::core::engine::{Core, lk};
use crate::notify::human as hu;
use crate::storage::journal::Level;

use super::stop_book::Late;

/// Снять перевод с учёта паузы получателя. Принимает: ядро, запись перевода. Ошибок нет: хеша нет — паузу он не держал.
pub(super) async fn lift(core: &Core, x: &Late) {
    let to = venue(&x.to);
    let Some(tx) = &x.clue.tx else { return };
    let lift = credited(&mut lk(&core.inner.risk), &to, tx);
    if !matches!(lift, Lift::Lifted { .. }) {
        return;
    }
    crate::core::risk::publish(core);
    let deps = &core.inner.deps;
    let name = hu::venue(&to.0);
    let text = format!("{}: ожидание прекращено человеком — пауза {name} «запись депозита не разобрана» снята: других таких переводов нет", x.deal);
    deps.log(Level::Warn, "core.control", Some(&to.0), text, None).await;
    let tg = hu::Msg::new(hu::WARN, format!("{name} снова торгует"))
        .kv("Была пауза", "запись депозита не разобрана")
        .line("Вы прекратили ожидание последнего перевода, который её держал. Монеты не зачислены: следующий перевод сюда может зависнуть так же")
        .id(&x.deal)
        .render();
    deps.notify("risk.auto_resumed", Some(&to.0), &tg).await;
}
