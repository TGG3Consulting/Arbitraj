//! Файл: notify/day_total_net.rs
//! Что делает: перенос решения 520 (release-1216) в линию 1218 — «Итог дня» главного меню Telegram по сетям. В новой
//! базе итоги сетей не складываются и подписываются валютой сети (решение 534 п. 4, 7; notify/menu_day_net.rs): строка на
//! сеть — сумма начислений окна 00:00 UTC → нажатие (notify/day_total.rs total) по сделкам этой сети. Сеть сделки — как у
//! итога дня сетей: сеть пары направления (core/day_pair.rs of_direction → core/day_pair_cycle.rs chain_of). Сеть не
//! определилась — отдельная строка «сеть не определена», в чужую сеть сделка не попадает. Сделки циклов DEX ↔ DEX — тоже
//! Deal (core/cycle_deal.rs) и входят в итог сети своей площадки DEX. Старая база (core/net_limits.rs on = нет) — текст
//! notify/day_total.rs text байт в байт прежний (одна строка USDT).
//! Кто вызывает: notify/menu_press.rs (menu_screen, код «tot»).
//! От чего зависит: notify/day_total.rs (DayTotal, total, day_start), core/ledger.rs (deals), core/day_pair.rs,
//! core/day_pair_cycle.rs, core/net_cash.rs (валюта сети), core/net_limits.rs (новая база).
//! Настройки: dex.net_currency, dex.chain (через core/net_cash.rs, core/chain.rs) — только чтение.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

use crate::core::deal::Deal;
use crate::core::engine::Core;
use crate::core::types::ChainId;

use super::day_total::{DayTotal, total};

/// Подпись строки сделок, чья сеть не определилась.
pub const NO_NET: &str = "сеть не определена";

/// Что делает: итоги окна по сетям. Сеть спрашивается только у сделок с начислением в окне. Принимает: сделки, момент
/// нажатия, сеть сделки (None — не определилась). Возвращает: сеть → итог (None — «сеть не определена»). Ошибок нет.
pub fn by_net(
    deals: &[Deal],
    now: DateTime<Utc>,
    net: impl Fn(&Deal) -> Option<String>,
) -> BTreeMap<Option<String>, DayTotal> {
    let date = now.date_naive();
    let mut groups: BTreeMap<Option<String>, Vec<Deal>> = BTreeMap::new();
    for d in deals {
        if d.day_book.iter().any(|e| e.date == date && e.at <= now) {
            groups.entry(net(d)).or_default().push(d.clone());
        }
    }
    groups
        .into_iter()
        .map(|(n, ds)| (n, total(&ds, now)))
        .collect()
}

/// Что делает: текст ответного сообщения новой базы. Принимает: итоги по сетям, момент нажатия, валюта сети по id.
/// Возвращает: заголовок и строку на сеть («сеть не определена» — последней, без валюты). Ошибок нет.
pub fn nets_text(
    nets: &BTreeMap<Option<String>, DayTotal>,
    now: DateTime<Utc>,
    unit: impl Fn(&str) -> String,
) -> String {
    let mut t = format!(
        "Итог дня {} 00:00 — {} UTC по сетям (у каждой сети своя валюта, итоги не складываются):",
        now.format("%Y-%m-%d"),
        now.format("%H:%M:%S")
    );
    if nets.is_empty() {
        t.push_str("\nСделок: 0");
    }
    // BTreeMap: None (сеть не определена) идёт первым — печатается последним.
    let named = nets.iter().filter_map(|(n, x)| n.as_ref().map(|n| (n, x)));
    for (n, x) in named {
        t.push_str(&format!("\nСеть {n}: {}", line(x, &format!(" {}", unit(n)))));
    }
    if let Some(x) = nets.get(&None) {
        t.push_str(&format!("\n{NO_NET}: {}", line(x, "")));
    }
    t
}

/// «1.5 USDC (факт 1.5, оценка позиций 0); сделок 2 (в плюсе 1, в минусе 1)». Ошибок нет.
fn line(x: &DayTotal, unit: &str) -> String {
    let r = |v: rust_decimal::Decimal| v.normalize();
    format!(
        "{}{unit} (факт {}, оценка позиций {}); сделок {} (в плюсе {}, в минусе {})",
        r(x.total_usd),
        r(x.fact_usd),
        r(x.estimate_usd),
        x.deals,
        x.plus,
        x.minus
    )
}

/// Что делает: «Итог дня» для меню. Старая база — notify/day_total.rs text (как раньше); новая — по сетям. Принимает:
/// ядро, момент нажатия. Возвращает: текст. Ошибок нет. Вызывать вне замков ядра (deals берёт копию под замком).
pub fn text(core: &Core, now: DateTime<Utc>) -> String {
    let deals = core.deals();
    if !crate::core::net_limits::on(core) {
        return super::day_total::text(&deals, now);
    }
    let net = |d: &Deal| {
        let p = crate::core::day_pair::of_direction(core, &d.direction);
        crate::core::day_pair_cycle::chain_of(&p).map(str::to_string)
    };
    let unit = |c: &str| {
        crate::core::net_cash::of_tag(core, Some(&ChainId(c.to_string())))
            .unwrap_or_else(|_| crate::core::net_cash::UNSET_LABEL.into())
    };
    nets_text(&by_net(&deals, now, net), now, unit)
}
