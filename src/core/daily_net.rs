//! Файл: core/daily_net.rs
//! Что делает: решение 534 (шаг 9 плана сетей; решение 516 п. 1, 517 п. 6) — итог дня и общий лимит дня ПО СЕТЯМ в
//! новой базе. Итог сети = сумма пар её сети (у каждой пары в новой базе своя сеть: «bingx:cex_dex@base»,
//! «dex_dex@base», «bingx:cex_cex@base» — day_pair.rs), в валюте сети (dex.net_currency); итоги разных сетей не
//! складываются. Лимит сети — risk.max_daily_loss_total_usd: вкладка сети → вся система (settings/net_read.rs; значение
//! «вся система» — каждой сети своё, в своей валюте).
//! Сетей в процессе несколько (chain_run::chains) — превышение лимита сети ставит на стоп только эту сеть
//! (Risk.chain_off, отметка Risk.chain_daily): новые сделки сети не начинаются, идущие доводятся, другие сети торгуют;
//! новый день (UTC) снимает сам (new_day), раньше — «Старт <сеть>» или общий «Старт». Сеть одна — лимит всей системы
//! и есть лимит сети: прежний «Стоп» (daily_limit.rs), значение — с вкладки сети.
//! «Сбросить лимит дня» общий — отметка и у каждой сети (Book.net_resets, mark_resets).
//! Решение 536: выключенная сеть (net_off.rs) — итог её пар остаётся на экране с отметкой «выключена», стопа по лимиту
//! дня и уведомления у неё нет (новых сделок и так нет; идущие доводятся).
//! Старая база (живая база BSC): ничего не считается — итог дня и общий лимит как раньше (DayView.nets пуст).
//! Кто вызывает: daily_commit.rs (check), daily_limit.rs (view, reset — mark_resets), risk.rs (snapshot — refresh),
//! day_roll.rs (new_day, report), notify/menu_day.rs (DayView.nets).
//! От чего зависит: day_pair_cycle.rs (сеть пары), day_view.rs, net_limits.rs, net_cash.rs (валюта), chain_run.rs,
//! risk.rs, settings/net_read.rs.
//! Настройки: risk.max_daily_loss_total_usd (вкладка сети → вся система) — только чтение.

use std::collections::BTreeMap;

use rust_decimal::Decimal;

use crate::core::types::ChainId;
use crate::notify::human::amount;
use crate::settings::read::At;

use super::day_view::{DayView, LimitReset, NetDay, PairDay};
use super::engine::{Core, lk};
use super::risk::Risk;

/// Имя настройки общего лимита дня (у сети — её значение).
pub const SETTING: &str = "risk.max_daily_loss_total_usd";

/// Что делает: итоги пар по сетям (пара без сети — не входит). Принимает: пары дня. Возвращает: сеть → (факт,
/// оценка). Ошибок нет.
pub fn sums(pairs: &BTreeMap<String, PairDay>) -> BTreeMap<String, (Decimal, Decimal)> {
    let mut out: BTreeMap<String, (Decimal, Decimal)> = BTreeMap::new();
    for (p, x) in pairs {
        if let Some(c) = super::day_pair_cycle::chain_of(p) {
            let e = out.entry(c.to_string()).or_default();
            e.0 += x.final_usd;
            e.1 += x.provisional_usd;
        }
    }
    out
}

/// Что делает: лимит дня сети: вкладка сети → вся система. Принимает: ядро, сеть. Возвращает: None — не задан.
/// Ошибок нет.
pub fn max(core: &Core, chain: &str) -> Option<Decimal> {
    let c = ChainId(chain.to_string());
    core.inner
        .deps
        .settings
        .decimal_net(SETTING, None, At::default(), || {
            super::net_limits::of_chain(core, Some(&c))
        })
        .ok()
}

/// Что делает: итог дня по сетям для экрана (новая база; старая — пусто). Принимает: ядро, итог дня (пары и отметки
/// сброса сетей). Возвращает: сеть → итог. Ошибок нет.
pub fn view(core: &Core, day: &DayView) -> BTreeMap<String, NetDay> {
    if !super::net_limits::on(core) {
        return BTreeMap::new();
    }
    sums(&day.pairs)
        .into_iter()
        .map(|(c, (fin, prov))| {
            let result = fin + prov;
            let reset = day.net_resets.get(&c).cloned();
            let day_of = (result, &day.pairs, Some(c.as_str()));
            let limit = max(core, &c).map(|m| super::circle_total::apart(core, m, reset.as_ref(), day.date, day_of));
            let tag = ChainId(c.clone());
            let currency = super::net_cash::of_tag(core, Some(&tag))
                .unwrap_or_else(|_| super::net_cash::UNSET_LABEL.into());
            let x = NetDay {
                currency,
                result_usd: result,
                final_usd: fin,
                provisional_usd: prov,
                limit_reset: reset,
                limit,
                stopped: None,
            };
            (c, x)
        })
        .collect()
}

/// Что делает: сетей в процессе несколько (стоп по лимиту дня — по сети, а не всей системы). Новая база только.
/// Принимает: ядро. Ошибок нет.
pub fn many(core: &Core) -> bool {
    super::net_limits::on(core) && !super::chain_run::chains(core).is_empty()
}

/// Что делает: экран — итоги сетей и их стоп по лимиту дня (Risk.chain_daily). Принимает: ядро, состояние риска (копия
/// для интерфейса). Ошибок нет.
pub fn refresh(core: &Core, r: &mut Risk) {
    r.day.nets = view(core, &r.day);
    let gone = super::net_off::off_set(core);
    for (c, x) in r.day.nets.iter_mut() {
        x.stopped = r.chain_daily.get(c).cloned();
        if x.stopped.is_none() && gone.contains(c) {
            x.stopped = Some(super::net_off::why());
        }
    }
}

/// Что делает: проверка лимитов сетей после пересчёта итога дня (сетей несколько): превышен — стоп только этой сети.
/// Принимает: ядро. Возвращает: (стопы сейчас: сеть, текст; тексты «лимит сети больше не превышен»). Ошибок нет.
pub fn check(core: &Core) -> (Vec<(String, String)>, Vec<String>) {
    if !super::net_limits::on(core) {
        return (Vec::new(), Vec::new());
    }
    let day = lk(&core.inner.risk).day.clone();
    let nets = view(core, &day);
    let multi = many(core);
    // Решение 536: выключенная сеть лимитом дня не останавливается и уведомлений не шлёт (до замка риска).
    let gone = super::net_off::off_set(core);
    let (mut stops, mut cleared) = (Vec::new(), Vec::new());
    let mut r = lk(&core.inner.risk);
    for (c, x) in &nets {
        let Some(l) = &x.limit else { continue };
        let was = r
            .day
            .nets
            .get(c)
            .and_then(|o| o.limit.as_ref())
            .is_some_and(|o| o.exceeded);
        let text = format!(
            "сеть {c}: убыток за день {} {} {}",
            amount(l.loss_usd, &x.currency),
            if l.exceeded {
                "больше лимита сети"
            } else {
                "из лимита сети"
            },
            amount(l.max_usd, &x.currency)
        );
        if multi && l.exceeded && !gone.contains(c) && !r.chain_off.contains_key(c) {
            r.chain_off.insert(c.clone(), text.clone());
            r.chain_daily.insert(c.clone(), text.clone());
            stops.push((c.clone(), text));
        } else if !l.exceeded && was && !gone.contains(c) && r.chain_daily.contains_key(c) {
            cleared.push(format!(
                "Лимит дня сети сейчас не превышен: {text}. Стоп сети снимется сам с новым днём (UTC) — или «Старт {c}»"
            ));
        }
    }
    r.day.nets = nets;
    drop(r);
    if !stops.is_empty() {
        super::risk::publish(core);
    }
    (stops, cleared)
}

/// Что делает: «Сбросить лимит дня» общий — отметка и у каждой сети (её итог в этот момент). Принимает: ядро, пары
/// книги дня, отметку (по итогу). Возвращает: отметки сетей. Ошибок нет: старая база — пусто.
pub fn mark_resets(
    core: &Core,
    pairs: &BTreeMap<String, PairDay>,
    mark: impl Fn(Decimal) -> LimitReset,
) -> BTreeMap<String, LimitReset> {
    if !super::net_limits::on(core) {
        return BTreeMap::new();
    }
    sums(pairs)
        .into_iter()
        .map(|(c, (f, p))| {
            let circles_usd = Some(super::circle_total::sum(pairs, Some(&c)));
            (c, LimitReset { circles_usd, ..mark(f + p) })
        })
        .collect()
}

/// Что делает: новый день (UTC) — снимает стопы сетей по лимиту дня (только поставленные этим модулем: причина в
/// chain_off та же). Принимает: состояние риска. Возвращает: сети, которые снова торгуют. Ошибок нет.
pub fn new_day(r: &mut Risk) -> Vec<String> {
    let mut out = Vec::new();
    for (c, why) in std::mem::take(&mut r.chain_daily) {
        if r.chain_off.get(&c) == Some(&why) {
            r.chain_off.remove(&c);
            out.push(c);
        }
    }
    out
}
