//! Файл: core/coin_group_flush.rs
//! Что делает: решение 394 (t179) — ОДИН общий возврат USDT группы докупки (вынесено из coin_group.rs — размер файла;
//! ревью 2 t179 — Н1, ревью 3 — Б1, Н2, Н4). Порядок:
//! - носитель — первая сделка группы, если её часть в пуле, иначе первая отложенная; правки — в самих записях учёта одним
//!   захватом замка (bear, share; решения 489, 587): wait снят у всех, у остальных — shared_in, у носителя — итог группы
//!   (GroupSum) и часть «идёт»; в базу — текущие записи (ledger_now.rs save_now);
//! - перегон готовится у носителя ОДНОЙ частью учёта на всю сумму (состояние «идёт»); сумма выше максимума вывода
//!   площадки (справочник сетей ядра) — куски не больше максимума (pieces), уходят ПО ОЧЕРЕДИ в той же задаче
//!   перегона, каждый со своим ID вывода (cash_return_pieces.rs); ниже минимума — одним выводом, как у одиночной;
//! - носитель уже известил о своём закрытии — «Итог группы» уйдёт отдельным сообщением по концу возврата
//!   (group_notice.rs, Н4);
//! - сохраняется СНАЧАЛА носитель (Pending на всю сумму и список сделок группы в GroupSum.deals), потом остальные
//!   (Н2); только потом перегон стартует.
//!
//! Падение процесса: до сохранения носителя — у всех сделок wait → при запуске «не вернулись» по своим суммам; после
//! носителя, до остальных — у остальных wait, но их ID есть в GroupSum.deals сохранённого носителя → при запуске они
//! «в общем возврате в сделке …» (ledger_load.rs), у носителя — «не вернулись» на всю сумму (ничего не числится
//! дважды и ничего не теряется); после всех — у носителя «не вернулись» на всю сумму (или на остаток кусков), у
//! остальных возврата нет («Перегнать» по сделке с общим возвратом — отказ, manual_cash.rs retry_block).
//! Кто вызывает: coin_group.rs (after_close, spawn_if_last).
//! От чего зависит: coin_group.rs (Part), deal_group.rs, cash_return_deal.rs (start_shares), group_notice.rs,
//! deal_closed.rs, ledger.rs (save_now), cash_return.rs (USDT площадки), transfers.rs (сеть вывода), dirctx_venue.rs
//! (запись справочника сетей), engine.rs.
//! Настройки: через cash_return.rs и transfers.rs (venue.quote_asset, venue.bsc_network).

use rust_decimal::Decimal;

use crate::core::types::VenueId;

use super::cash_return_parts::Spot;
use super::cash_return_split::Share;
use super::coin_group::Part;
use super::deal::Deal;
use super::deal_group::GroupSum;
use super::engine::{Core, lk};

/// Что делает: максимум вывода USDT площадки возврата `v` — в той же сети, которой идёт сам вывод (ревью 4 t179, Н11):
/// USDT площадки — как у перегона (cash_return::usdt: тикер venue.quote_asset, адрес USDT ядра), сеть — как у вывода
/// (transfers::network: своя запись справочника сетей площадки, иначе venue.bsc_network), запись справочника — по
/// тикеру и этой сети (dirctx_venue::quote_network). Было: сеть прямо из venue.bsc_network — у площадки, чья запись
/// справочника названа иначе, максимум брался из другой записи или не находился. Принимает: ядро, площадку.
/// Возвращает: максимум; нет данных (DEX, справочника нет, сеть не найдена) или 0 — None. Ошибок нет.
pub(super) fn return_parts(
    core: &Core,
    v: &VenueId,
    to: &VenueId,
    total: Decimal,
    cargo: super::cash_return::Cargo,
) -> (Option<Decimal>, Vec<(VenueId, Decimal)>) {
    let info = super::cash_return::route_in(core, v, to, cargo.own, cargo.cur)
        .ok()
        .and_then(|usdt| {
            let net = super::transfers::network(core, &usdt, v).ok()?;
            super::dirctx_venue::quote_network(core, v, &usdt.ticker, &net)
        });
    let max = info
        .as_ref()
        .and_then(|i| i.withdraw_max)
        .filter(|m| !m.is_zero());
    let split = match info.filter(|i| i.use_net_withdrawal_budget) {
        Some(i) => super::withdraw_amount::group_parts(total, &i)
            .unwrap_or_else(|_| vec![total])
            .into_iter()
            .map(|q| (v.clone(), q))
            .collect(),
        None => pieces(v, total, max),
    };
    (max, split)
}

/// Что делает: сумма общего возврата кусками, каждый НЕ БОЛЬШЕ максимума вывода (ревью 4, Н10): кусок —
/// total / ⌈total / max⌉, округлённый вверх до 8 знаков, но не больше максимума (вниз до 8 знаков); куски такого
/// размера, пока остаток больше максимума, последний — остаток (он не больше максимума и больше нуля). Сумма кусков =
/// total. Сумма не выше максимума или максимума нет — один кусок. Принимает: площадку, сумму, максимум.
/// Возвращает: [(площадка, кусок)]. Ошибок нет.
pub fn pieces(from: &VenueId, total: Decimal, max: Option<Decimal>) -> Vec<(VenueId, Decimal)> {
    use rust_decimal::RoundingStrategy as R;
    let Some(max) = max.filter(|m| total > *m && *m > Decimal::ZERO) else {
        return vec![(from.clone(), total)];
    };
    let n = (total / max).ceil();
    let each = (total / n)
        .round_dp_with_strategy(8, R::AwayFromZero)
        .min(max.round_dp_with_strategy(8, R::ToZero));
    if each <= Decimal::ZERO {
        return vec![(from.clone(), total)];
    }
    let mut out = vec![];
    let mut left = total;
    while left > max {
        out.push((from.clone(), each));
        left -= each;
    }
    out.push((from.clone(), left));
    out
}

/// Сделка группы, чья выручка ушла в общий возврат носителя: ожидание снято, строка хронологии. Принимает: запись учёта
/// (под замком), носителя, подпись валюты. Ошибок нет.
fn share(d: &mut Deal, bearer: &str, cur: &str) {
    if let Some(x) = d.group.as_mut() {
        x.wait = None;
        x.shared_in = Some(bearer.to_string());
    }
    d.note(format!("Возврат {cur}: 0 — общий возврат группы в сделке {bearer} (решение 394)"));
}

/// Носитель общего возврата: группа, часть «идёт» (или «не вернулись») и новые строки рабочей копии — в запись учёта.
/// Принимает: запись учёта (под замком), рабочую копию, сколько строк было у неё в начале, площадку части, остальных, был
/// ли общий возврат раньше и один ли вывод у группы (split); booked — выручка остальных по их K (решение 770). Ошибок нет.
fn bear(d: &mut Deal, work: &Deal, had: usize, from: &VenueId, (others, booked): (&[&Part], Option<Decimal>), (was, split): (bool, bool)) {
    let part = super::cash_return_parts::part(work, &super::cash_return_parts::Spot::from(from));
    if let Some(x) = d.group.as_mut() {
        x.wait = None;
        x.shared_in = None;
        (x.left, x.split) = (was, split);
        if !others.is_empty() {
            x.sum = Some(GroupSum {
                deals: others.iter().map(|p| p.deal.clone()).collect(),
                others: others.iter().filter_map(|p| p.result).sum(),
                usdt: others.iter().map(|p| p.amount).sum(),
                // Валюта самой выручки: часть с обменом подписана уже получаемой.
                cur: others[0].way.cur().or_else(|| part.and_then(|p| p.cur())).map(str::to_string),
            });
            x.booked = booked;
        }
    }
    if let Some(p) = part {
        super::cash_return_parts::put(d, p.clone());
    }
    // Решение 770: маршрут части нашли на копии (cash_return_deal.rs start_shares) — без него пришедшее не обменялось бы. K и основные валюты там не меняются; узнанное — тоже сюда.
    if let Some(c) = &work.cash {
        let spot = super::cash_return_parts::Spot::from(from);
        let own = c.ways.iter().find(|x| x.at == spot.at && x.no == spot.no).map(|x| x.back.clone());
        super::cash_return_way::keep(d, &spot, own);
        super::deal_cash::learned(d, work);
    }
    for (_, t) in work.timeline.iter().skip(had) {
        d.note(t.clone());
    }
    // Ревью 3, Н4: носитель уже известил о закрытии — «Итог группы» отдельным сообщением по концу возврата.
    super::group_notice::mark(d);
}

/// Во сколько в валюте сети выручка остальных записана по их K. None — столько же, сколько по K носителя, снимка валют нет или K нет: поправки не будет. Ошибок нет.
fn booked(core: &Core, lead: &Deal, others: &[&Part]) -> Option<Decimal> {
    let first = others.first().filter(|_| lead.cash.is_some())?;
    let value = |d: &Deal, sum: Decimal| super::deal_cash::value_in(d, &first.from, first.way.cur(), sum).ok();
    let theirs = {
        let deals = lk(&core.inner.deals);
        others.iter().map(|p| value(deals.get(&p.deal)?, p.amount)).sum::<Option<Decimal>>()?
    };
    (value(lead, others.iter().map(|p| p.amount).sum())? != theirs).then_some(theirs)
}

/// Что делает: общий возврат группы. Решение 770: разные валюты и разные маршруты одной суммой не вернуть — на каждый путь (coin_group.rs Way) свой возврат: свой носитель,
/// вывод, комиссия и куски. Без списка валют путь один. Принимает: ядро, группу, части, был ли flush раньше. Ошибок нет.
pub(super) async fn flush(core: &Core, g: &str, parts: Vec<Part>, was: bool) {
    let split = parts.iter().any(|p| p.way != parts[0].way);
    let mut left = parts;
    while let Some(way) = left.first().map(|p| p.way.clone()) {
        let (mine, rest): (Vec<Part>, Vec<Part>) = left.into_iter().partition(|p| p.way == way);
        left = rest;
        Box::pin(one(core, g, mine, (was, split))).await;
    }
}

/// Что делает: общий возврат частей одного пути одним перегоном (порядок — в шапке). Принимает: ядро, группу, части, был ли flush
/// раньше (тогда это сделка, закрывшаяся после общего возврата, — «была частью группы», свой возврат) и несколько ли выводов у группы. Ошибок нет.
async fn one(core: &Core, g: &str, parts: Vec<Part>, (was, split): (bool, bool)) {
    let Some(bearer) = super::deal_closed_group::bearer(g, &parts).cloned() else { return };
    let others: Vec<&Part> = parts.iter().filter(|p| p.deal != bearer.deal).collect();
    let total: Decimal = parts.iter().map(|p| p.amount).sum();
    // Решение 587: перегон готовится на рабочей копии, а в учёт идут только правки (bear) — копия стёрла бы чужие.
    let lead = lk(&core.inner.deals).get(&bearer.deal).cloned();
    let Some(mut lead) = lead else { return };
    // Решения 530, 770: подписи возврата — валюта денег сделки на площадке возврата.
    let cur = bearer.way.cur().map_or_else(|| super::net_cash::label_deal(core, &lead, &bearer.from), str::to_string);
    let booked = booked(core, &lead, &others);
    let had = lead.timeline.len();
    let why = if was {
        format!("была частью группы {g}, общий возврат группы ушёл раньше — свой возврат")
    } else {
        format!(
            "общий возврат {} группы {g}: {total} (сделки {}) — затраты возврата один раз, в этой сделке",
            cur,
            parts.iter().map(|p| p.deal.as_str()).collect::<Vec<_>>().join(", ")
        )
    };
    lead.note(format!("{why} (решение 394)"));
    let net = super::cex_net::of_deal(&core.inner.deps.settings, &lead).cloned();
    let lot = Share { from: Spot::from(&bearer.from), amount: total, cur: bearer.way.cur().map(str::to_string) };
    let mut jobs = Box::pin(super::cash_return_deal::start_shares(
        core,
        &mut lead,
        vec![lot],
        &others.iter().map(|p| p.deal.clone()).collect::<Vec<_>>(),
    ))
    .await;
    // Решение 770: максимум вывода — той валюты, которой подписана часть.
    let cargo = super::cash_return::Cargo { own: super::cex_net::Own::Coin(net.as_ref()), cur: jobs.first().and_then(|j| j.cur.as_deref()) };
    let (max, split) = return_parts(core, &bearer.from, &lead.direction.buy_on, total, cargo);
    // Ревью 3, Б1: выше максимума вывода — куски по очереди в ОДНОЙ задаче и одной части учёта (cash_return_pieces.rs).
    // Решение 770: сначала обмен — кусками поедет полученное (cash_return_unasked.rs).
    if split.len() > 1
        && let Some(j) = jobs.first_mut().filter(|j| j.first == super::cash_return_job::First::Nothing)
    {
        lead.note(format!(
            "Возврат {} {total} выше максимума вывода {} ({}) — {} выводами по очереди: {} (решение 394)",
            cur,
            max.unwrap_or_default(),
            bearer.from.0,
            split.len(),
            split
                .iter()
                .map(|(_, a)| a.to_string())
                .collect::<Vec<_>>()
                .join(" + ")
        ));
        j.pieces = split.into_iter().map(|(_, a)| a).collect();
    }
    // Решение 489 (ревью 4): носитель и остальные — в учёт памяти одним захватом замка: читатели ожиданий и частей
    // (резерв возвратов cash_return_hold.rs, просадка drawdown_pending.rs, держатель сети net_hold.rs) видят либо всё до
    // общего возврата, либо всё после — без задвоения суммы и без пропажи держателя. Порядок записи в базу — прежний.
    let (lead, notice, total_msg) = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(&bearer.deal) else { return };
        bear(d, &lead, had, &bearer.from, (&others, booked), (was, split));
        // Перегон не начат (страховка «не вернулись») — отложенные уведомления носителя уходят сразу.
        let (notice, total_msg) = if jobs.is_empty() {
            (super::deal_closed::take_ready(d), super::group_notice::take(d))
        } else {
            (None, None)
        };
        let lead = d.clone();
        for p in &others {
            if let Some(d) = deals.get_mut(&p.deal) {
                share(d, &bearer.deal, &cur);
            }
        }
        (lead, notice, total_msg)
    };
    // Ревью 3, Н2: носитель — первым (см. шапку), потом остальные.
    let mut refused = Box::pin(super::ledger::save_now(core, &bearer.deal)).await;
    // Кто-то не записан — дальше не пишем: после падения у остальных в базе их прежнее ожидание (wait).
    for p in &others {
        if refused.is_some() {
            break;
        }
        refused = Box::pin(super::ledger::save_now(core, &p.deal)).await;
    }
    if let Some(w) = notice {
        Box::pin(super::deal_closed::send(core, &lead, &w)).await;
    }
    if let Some(t) = total_msg {
        Box::pin(super::group_notice::send(core, &lead, &t)).await;
    }
    // Решение 587: без записи всех сделок группы перевод не начинается — «не вернулись» на всю сумму, решает человек.
    for j in jobs {
        Box::pin(j.start_recorded(core, refused.as_deref())).await;
    }
}
