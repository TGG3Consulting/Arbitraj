//! Файл: core/manual_own/left.rs
//! Что делает: решение 587 (критика реализации, В3) — после закрытия «Продано вручную» бот читает баланс монеты там, где
//! она лежала: осталось больше, чем числится за другими сделками, — строка «на {V} ещё N — проверьте» (человек продал не
//! всё, или бот продал не всё, что думал). Закрытие и перевод денег чтения не ждут; отказа нет. Баланс не прочитан — так и
//! сказано.
//! Кто вызывает: sold.rs.
//! От чего зависит: manual_halted.rs (free_of), remain_others.rs (монеты других сделок), dust.rs (шаг пары),
//! dex_account.rs, venue_ticker.rs, notify/human.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::deal::Deal;
use crate::core::engine::Core;
use crate::core::remain_others::{Others, on_account};
use crate::notify::human as hu;

/// Монеты сверх других сделок. Принимает: ядро, закрытую сделку (at — где были монеты). Возвращает: строку для ответа и
/// хронологии; None — лишнего нет. Ошибок нет: баланс не прочитан — строкой.
pub async fn line(core: &Core, d: &Deal) -> Option<String> {
    let (v, t) = (hu::venue(&d.at.0), &d.direction.asset.ticker);
    let free = async {
        let x = crate::core::dex_account::venue_of(core, d, &d.at).await?;
        crate::core::manual_halted::free_of(core, x.as_ref(), &d.at, d.held_asset()).await
    };
    let free = match Box::pin(free).await {
        Ok(f) => f,
        Err(e) => return Some(format!("баланс {t} на {v} не прочитан ({e}) — проверьте, не осталось ли монет")),
    };
    let on = crate::core::venue_ticker::ticker_on(core, &d.direction.asset, &d.at);
    // Решение 770: пыль — по правилам пары, в которой продал человек.
    let cash = super::human_sale::pair(d, &d.at, super::human_sale::cur_at(d, &d.at));
    let small = |q| crate::core::dust::is_dust(core, &d.at, &on, &cash, q, Decimal::ZERO);
    text(free, &on_account(core, d, &d.at), &v, t, small)
}

/// Строка по числам. Принимает: свободно на счёте, монеты других сделок, площадку, тикер, «меньше шага ордера».
pub fn text(free: Decimal, o: &Others, v: &str, t: &str, small: impl Fn(Decimal) -> bool) -> Option<String> {
    let others = o.qty + o.leaving_qty + o.pending.iter().map(|p| p.record).sum::<Decimal>();
    let more = free - others;
    if more <= Decimal::ZERO || small(more) {
        return None;
    }
    let shared = if o.unclear.is_empty() {
        String::new()
    } else {
        format!(" (среди них могут быть монеты сделок {})", o.unclear.join(", "))
    };
    Some(format!("на {v} ещё {} {t} — проверьте{shared}", hu::qty(more)))
}
