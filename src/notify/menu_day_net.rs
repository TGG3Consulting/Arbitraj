//! Файл: notify/menu_day_net.rs
//! Что делает: решение 534 (шаг 9 плана сетей) — итог дня по сетям в меню Telegram («Лимит дня», «Состояние»): у каждой
//! сети свой итог, свой лимит дня (risk.max_daily_loss_total_usd: вкладка сети → вся система) и своя валюта; итоги
//! сетей не складываются в одно число. Старая база (Risk.day.nets пуст) — заголовок ровно прежний (итог всей системы в
//! USDT и общий лимит). Подпись суммы пары — валюта её сети (unit).
//! Кто вызывает: notify/menu.rs (state), notify/menu_day.rs (day, venue_lines).
//! От чего зависит: core/risk.rs (Risk), core/day_view.rs (NetDay, LimitView), core/day_pair_cycle.rs (сеть пары),
//! notify/menu_day.rs (limit_line).
//! Настройки: нет.

use crate::core::day_pair_cycle::chain_of;
use crate::core::day_view::{LimitView, NetDay};
use crate::core::risk::Risk;

/// Что делает: валюта суммы пары — валюта её сети (новая база), иначе «USDT» (старая база, как раньше).
/// Принимает: Risk, id пары. Ошибок нет.
pub fn unit<'a>(r: &'a Risk, p: &str) -> &'a str {
    chain_of(p)
        .and_then(|c| r.day.nets.get(c))
        .map_or("USDT", |n| n.currency.as_str())
}

/// «X из Y <валюта> — достигнут». Принимает: лимит, валюту. Ошибок нет.
pub fn of_in(l: &LimitView, unit: &str) -> String {
    format!(
        "{} из {} {unit}{}",
        l.loss_usd,
        l.max_usd,
        if l.exceeded {
            " — достигнут"
        } else {
            ""
        }
    )
}

/// Строка сети: «Сеть base: итог −3 USDC (факт −1, оценка −2), лимит 3 из 2 USDC — достигнут, сеть остановлена».
/// Принимает: id сети, итог сети. Ошибок нет.
fn line(c: &str, x: &NetDay) -> String {
    let lim = x
        .limit
        .as_ref()
        .map(|l| format!(", лимит дня сети {}", of_in(l, &x.currency)))
        .unwrap_or_else(|| ", лимит дня сети не задан (risk.max_daily_loss_total_usd)".into());
    let reset = x
        .limit_reset
        .as_ref()
        .map(|r| format!(" (сброшен {} — {})", r.at.format("%H:%M:%S UTC"), r.by))
        .unwrap_or_default();
    format!(
        "Сеть {c}: итог {} {} (факт {}, оценка позиций {}){lim}{reset}{}",
        x.result_usd,
        x.currency,
        x.final_usd,
        x.provisional_usd,
        if x.stopped.is_some() {
            ", сеть остановлена"
        } else {
            ""
        }
    )
}

/// Что делает: заголовок итога дня. Старая база — «Итог дня <дата>: X USDT (факт, оценка)» и строка общего лимита, как
/// раньше; новая — «Итог дня <дата> по сетям:» и строка каждой сети. Принимает: Risk. Ошибок нет.
pub fn head(r: &Risk) -> String {
    let d = &r.day;
    if d.nets.is_empty() {
        return format!(
            "Итог дня {}: {} USDT (факт {}, оценка позиций {})\n{}",
            d.date,
            d.result_usd,
            d.final_usd,
            d.provisional_usd,
            super::menu_day::limit_line(r)
        );
    }
    let mut t = format!(
        "Итог дня {} по сетям (у каждой сети своя валюта и свой лимит):",
        d.date
    );
    for (c, x) in &d.nets {
        t.push('\n');
        t.push_str(&line(c, x));
    }
    t
}
