//! Файл: core/manual_relay.rs
//! Что делает: решение 235 (Тигран, 08.11.2026) — кнопка «Продать и перегнать» (у алерта и у остановленной сделки):
//! «делается один запрос по всем биржам и DEX, у кого самая топовая цена с учётом всех затрат — перекидываем туда и
//! сразу продаём, даже если цена ушла, и возвращаем USDT туда, откуда началась сделка; фиксируем убыток или прибыль».
//! Один проход оценки (все цели — параллельно): «продать здесь» (trade_ops::deal_value, кошельком сделки) и перегон
//! на каждую площадку, где монету можно продать (relay_value::value_at — выручка в USDT после ВСЕХ затрат перевода:
//! комиссия вывода, налог перевода, минимумы вывода и депозита, приход-пыль = 0). Цель: у монеты там рынок, приём по
//! BSC и продажа через API (справочник монет), venue.enabled = да, площадка не на паузе; биржа-цель — только если её
//! разрешают правила биржа ↔ биржа относительно пути монеты (решение 249, cex_link::relay_block: venue.cex_cex и список
//! venue.cex_cex_deny каждой биржи пути монеты — дополнение 10.11); DEX — кошельком по маппингу
//! (dex_account::for_relay, решение 185), кошелёк не на паузе (решение 230). С площадки, где лежит монета, перегона нет,
//! если вывод с неё закрыт, она или её кошелёк на паузе, или она уже отказала в выводе в этой сделке — тогда только
//! «здесь». Выбор — наибольшая выручка; здесь не хуже — продажа здесь. Иначе перевод (transfers::send_trade: у DEX —
//! зачисление по блокчейну, решение 151) и сразу продажа там по рынку кнопкой (sell::market, sell::BUTTON — без порогов
//! убытка, manual_sell.rs). Перегон — один (цикла перегонов stuck.max_relays нет). Возврат USDT на площадку покупки —
//! общий шаг закрытия (ledger::finish → cash_return_deal.rs, флаг deal.return_usdt, решения 101, 138, 227); итог сделки —
//! как обычно. Оценка каждой площадки (выручка или причина) — строкой в хронологию сделки и журнал core.manual_relay.
//! Перевод не состоялся (отказ, исход известен) — монеты на месте: продажа здесь кнопкой; монет нет или исход
//! неизвестен — сделка остановлена, итог кнопки — причина.
//! Решение 413 (ревью t198, Б2): оценка и вывод — доля сделки по факту счёта (sell_fact::before).
//! Решение 526: «здесь» — по факту пробы продажи (relay_probe.rs); исключено и целей нет — остановка с причиной.
//! Решение 661: «здесь» — с отрезом мусорного хвоста (sell_split::cut, Way::Button): часть чистыми + оценка хвоста; выбрано
//! «здесь» — продаётся часть (relay_part::market, split), остаток возвращается сюда же за новой оценкой площадок.
//! Решение 770: цель считается в той паре, за которую монету там продадут, по K сделки (relay_target.rs); её снимок едет в relay_to и пишется вместе с «переводом».
//! Нажали по показанной цене (shown_net.rs) — везут, только если цель после дороги не хуже неё: предел — о продаже здесь, и у чужой площадки его нет. Иначе — отказ с нынешними числами, до перевода.
//! Кто вызывает: core/manual_sell.rs (relay_again), core/manual.rs (sell_now), core/manual_halted.rs (sell_halted) — при ret = «Продать и перегнать».
//! От чего зависит: relay_value.rs, trade_ops.rs, transfers.rs, fills.rs, sell.rs, dex_account.rs, wallet_pause.rs,
//! withdraw_refused.rs, relay_here.rs (place), manual_halted.rs (on_hand, set_qty),
//! manual_relay_targets.rs (цели), manual_outcome.rs, ledger.rs.
//! Настройки: через manual_relay_targets.rs — venue.enabled, venue.cex_cex; через relay_value.rs — venue.quote_asset и др.

use futures_util::future::join_all;
use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::notify::human as hu;
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::Core;
use super::sell::BUTTON;
use super::sell_split::{Cut, Way};

/// Куда продавать.
#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    /// Продать здесь (здесь не хуже лучшей цели, или целей нет).
    Here,
    /// Перегнать на площадку и продать там: ожидаемая выручка USDT после затрат перевода.
    There(VenueId, Decimal),
}

/// Выбор (чистая функция): наибольшая выручка цели (> 0) против выручки здесь. Цель лучше здесь, если здесь нет
/// котировки или выручка цели больше. Принимает: выручку здесь (None — нет котировки), оценённые цели. Возвращает: Pick.
/// Ошибок нет.
pub fn pick(here: Option<Decimal>, targets: &[(VenueId, Decimal)]) -> Pick {
    let best = targets
        .iter()
        .filter(|(_, v)| *v > Decimal::ZERO)
        .max_by(|a, b| a.1.cmp(&b.1));
    match best {
        Some((to, v)) if here.is_none_or(|h| *v > h) => Pick::There(to.clone(), *v),
        _ => Pick::Here,
    }
}

/// «Продать и перегнать» кнопкой: проход оценки, выбор, перегон (если лучше) и продажа по рынку кнопкой. Принимает:
/// ядро, сделку (шаг Selling, количество — по реальному балансу, deal.return_usdt = true). Ошибок нет: итог — событием
/// кнопки (manual_outcome.rs) и в хронологии сделки.
pub async fn run(core: &Core, deal: Deal) {
    // Решение 413 (ревью t198, Б2; живая кнопка WKC 18.11 перегнала 5 915 283 179 — все монеты счёта, и второй сделки):
    // оценка и вывод — только доля сделки по факту счёта (как перед продажей, sell_fact.rs); перегон идёт сразу после
    // оценки (relay_to), отдельного чтения перед выводом нет — тот же факт. None — алерт / закрыта, итог кнопки отправлен.
    let Some(mut deal) = Box::pin(super::sell_fact::before(core, deal, BUTTON)).await else {
        return;
    };
    // Решение 413 (пятое ревью t198): остаток зачисления «не присвоено» не решён — с этой биржи не перегоняем: продажа
    // здесь кнопкой, остаток решит тихий момент счёта (credit_rest.rs).
    if super::credit_fact::rest(&deal).is_some() {
        deal.note("Продать и перегнать: остаток зачисления на этой бирже не решён — перегона нет, продажа здесь");
        return Box::pin(super::sell::market(core, deal, BUTTON)).await;
    }
    // Решение 770: «здесь» — по цене, которую даст сама продажа кнопкой.
    super::sell_for::who(&mut deal, true);
    let a = deal.held_asset().clone();
    let raw = super::relay_part::with_parts(super::trade_ops::deal_quote(core, &deal)).await;
    let upper_here = raw.as_ref().ok().map(|(amount, _, _)| *amount);
    // Решение 770: за что здесь заплатят — для пути домой.
    let paid = super::relay_target::paid(&deal, raw.as_ref().ok().map(|x| &x.1));
    // Решение 526: валовой выход той же котировки — база для недостачи пробы (relay_probe.rs).
    let gross = raw.as_ref().ok().map(|(_, q, _)| deal.qty * q.avg_price);
    // Решение 528: глубины здесь не на всё — доступная часть (relay_part.rs); при полной глубине — None, как раньше.
    let part = match &raw {
        Err(_) => super::relay_part::here(core, &deal).await,
        Ok(_) => None,
    };
    let paid = part.as_ref().and_then(|p| super::relay_target::paid_part(&deal, p)).or(paid);
    // Решение 661: хвост дешевле границы — «здесь» по части и оценке хвоста; ордер посчитает часть заново под ходом.
    let lot = match &raw {
        Ok(x) => match super::sell_split::cut(core, &deal, x, Way::Button).await {
            Cut::Part(l) => Some(l),
            _ => None,
        },
        Err(_) => None,
    };
    let here = super::sell_turn_fresh::settled(core, &deal, raw)
        .await
        .map(|x| x.0)
        .map_err(|e| e.message);
    let (mut list, mut skipped) = super::manual_relay_targets::targets(core, &deal);
    // Решение 528: площадка держит от вывода не меньше количества (при venue.withdraw_ready_wait_ms) — целей нет.
    if let Some(w) = super::relay_locked::locked(core, &deal).await {
        list.clear();
        skipped.push(w);
    }
    // Решение 770: путь домой выручки — у обеих сторон (relay_target.rs Back).
    let back = super::relay_target::Back::of(core, &deal, list.iter().map(|to| (to, &a)), paid.as_ref());
    let here_now = Box::pin(back.here(core, &deal, here.as_ref().ok().copied(), paid.as_ref())).await;
    let (d, a) = (&deal, &a);
    // Решение 528 (Б1): глубины здесь или на цели не на всё — цель и «здесь» на одном S (relay_part_target.rs).
    let f_h = part.as_ref().map(|p| p.qty);
    let vals = join_all(list.iter().map(|to| async move {
        let acc = super::dex_account::for_relay(core, d, to).ok().flatten();
        let (pr, ht, went) = super::relay_target::price(core, d, to, a, acc.as_ref(), f_h, back, here_now).await;
        let r = if super::manual_price::needs_individual_return(core, d) {
            match pr {
                Ok(p) if p.net > Decimal::ZERO => {
                    super::relay_target::returned(core, d, to, &p, &went).await
                }
                Ok(p) => Ok(p.net),
                Err(e) => Err(e),
            }
        } else {
            // Решение 516: выручку с цели в другой валюте вернуть нечем — цель не годится (relay_currency.rs).
            // Перенос 528 в линию 1218: затраты круга (usdt_return_circle_cost, удалён a4ab9a8c3) не переносятся; оценка
            // цели — на доступной части (pr, relay_part_target.rs).
            match super::relay_currency::block(core, d, to) {
                Some(why) => Err(why),
                None => pr.map(|p| p.net),
            }
        };
        let r = r.and_then(|v| went.way.clone().map(|_| v));
        (to.clone(), r, ht, went)
    }))
    .await;
    // Решение 247, п. Д: продажа здесь уже откатилась по minOut — оценка «здесь» из той же модели завышена; помечаем
    // (сама продажа здесь пойдёт кнопкой с пере-замером выхода, sell::market → remeasure::Guard::Any).
    let failed = hu::min_out_failed(deal.alert_was.as_ref().and_then(|a| a.error.as_deref()));
    let mark = if failed {
        " (по модели — продажа по ней откатилась по minOut; продажа здесь — с пере-замером)"
    } else {
        ""
    };
    // Решение 526: факт пробы продажи здесь (метка в тексте отказа) — «здесь» = min(модель, R) или исключено.
    let err = deal.alert_was.as_ref().and_then(|a| a.error.as_deref());
    let probe = err.and_then(crate::gateway::sell_probe::SellProbe::parse);
    let cash = super::net_cash::of_deal(core, &deal, &deal.at).ok(); // перенос в линию 1218: валюта сети вместо LEDGER_QUOTE
    let probed = super::relay_probe::here(probe.as_ref(), here.as_ref().ok().copied(), gross, cash.as_deref());
    let mut lines = vec![match &here {
        Ok(v) => format!("здесь ({}): {}{}{mark}", deal.at.0, hu::usd(*v), super::relay_target::told_here(Some(*v), here_now)),
        Err(e) => format!("здесь ({}): нет котировки — {e}", deal.at.0),
    }];
    match &probed {
        super::relay_probe::Here::Model => {}
        super::relay_probe::Here::ModelNote(t) => lines.push(format!("здесь по пробе: {t}")),
        super::relay_probe::Here::Capped(_, t) => lines.push(format!("здесь по пробе: {t}")),
        super::relay_probe::Here::Excluded(t) => lines.push(format!("здесь — не в выборе: {t}")),
    }
    if let Some(p) = &part {
        lines.push(format!(
            "здесь доступная часть {} из {}: {} (решение 528)",
            p.qty,
            deal.qty,
            hu::usd(p.net)
        ));
    }
    if let Some(l) = &lot {
        lines.push(format!(
            "здесь по частям: {} не дешевле {} — {}, хвост {} — по оценке {} (решение 661)",
            l.qty,
            l.price,
            hu::usd(l.net),
            deal.qty - l.qty,
            hu::usd(l.rest)
        ));
    }
    for (to, r, ht, went) in &vals {
        let at_s = ht.map_or(String::new(), |(s, h)| {
            format!(" (на доступной части {s} из {}; здесь на ней {})", deal.qty, hu::usd(h))
        });
        lines.push(match r {
            Ok(v) => format!("{}: {} после затрат перевода{}{at_s}", to.0, hu::usd(*v), went.told()),
            Err(e) => format!("{}: не оценена — {e}", to.0),
        });
    }
    // Решение 770: показанная цена; цель, посчитанная на части, сверяется с её долей.
    let least = |s: Option<Decimal>| super::shown_net::least(core, &deal, s.unwrap_or_else(|| super::relay_part::qty(&deal)));
    let mut low: Option<(VenueId, Decimal, Decimal)> = None;
    // Решение 528 (Б1): «здесь» на S у целей, оценённых на части. Сравнивают за вычетом пути домой (went).
    let mut on_s: Vec<(VenueId, Decimal, Option<Decimal>)> = vec![];
    for (t, r, ht, went) in &vals {
        let (Ok(r), Ok(way)) = (r, &went.way) else { continue };
        let v = *r - *way;
        match least(ht.map(|x| x.0)).filter(|least| v < *least) {
            Some(least) if low.as_ref().is_none_or(|x| v > x.1) => low = Some((t.clone(), v, least)),
            Some(_) => {}
            None => on_s.push((t.clone(), v, went.here)),
        }
    }
    lines.extend(skipped);
    let ok: Vec<(VenueId, Decimal)> = on_s.iter().map(|(t, v, _)| (t.clone(), *v)).collect();
    let here_pick = match &probed {
        super::relay_probe::Here::Model | super::relay_probe::Here::ModelNote(_) => lot
            .as_ref()
            .map(|l| l.net + l.rest)
            .or(here.as_ref().ok().copied())
            .or(upper_here)
            .or(part.as_ref().map(|p| p.net)),
        super::relay_probe::Here::Capped(v, _) => Some(*v),
        super::relay_probe::Here::Excluded(_) => None,
    };
    // Откуда бы ни взялась выручка здесь — её путь домой вычитается один раз, тут.
    let here_pick = Box::pin(back.here(core, &deal, here_pick, paid.as_ref())).await;
    if let (None, Some((to, v, least)), false) = (here_pick, &low, ok.iter().any(|(_, v)| *v > Decimal::ZERO)) {
        let cur = deal.cash.as_ref().map_or("USDT", |c| c.unit.as_str());
        let why = format!("«Продать и перегнать»: не перегнано — на {} после затрат сейчас {}, меньше показанных {}; {}", hu::venue(&to.0), hu::amount(*v, cur), hu::amount(*least, cur), lines.join("; "));
        return super::manual_price_exec::stop(core, deal, &why).await;
    }
    // К1 (решение 526): «здесь» исключено и целей с выручкой нет — не продажа здесь (тот же откат по кругу), а остановка.
    if matches!(probed, super::relay_probe::Here::Excluded(_))
        && !ok.iter().any(|(_, v)| *v > Decimal::ZERO)
    {
        let why = format!(
            "«Продать и перегнать»: оценка площадок — {}; выбора нет — продажа здесь не исполнима, целей перегона нет, нужна ручная продажа",
            lines.join("; ")
        );
        return super::manual_price_exec::stop(core, deal, &why).await;
    }
    let choice = if on_s.iter().any(|x| x.2.is_some()) {
        super::relay_part_target::pick_s(here_pick, &on_s)
    } else {
        pick(here_pick, &ok)
    };
    let text = format!(
        "«Продать и перегнать»: оценка площадок — {}; выбор — {}",
        lines.join("; "),
        match &choice {
            Pick::Here => format!("продать здесь ({})", deal.at.0),
            Pick::There(to, v) => format!("перегон на {} ({})", to.0, hu::usd(*v)),
        }
    );
    deal.note(text.clone());
    super::ledger::save(core, &deal).await;
    core.inner
        .deps
        .log(
            Level::Info,
            "core.manual_relay",
            Some(&deal.at.0),
            format!("{}: {text}", deal.id),
            None,
        )
        .await;
    match choice {
        // Решение 528: часть здесь — продажа под пределом части (в куче); без части — как раньше.
        Pick::Here => match (lot, part) {
            // Решение 661: хорошая часть; остаток — снова оценка площадок (sell_next::button_relay).
            (Some(l), _) => super::relay_part::market(core, deal, l.qty, true).await,
            (None, None) => super::sell::market(core, deal, BUTTON).await,
            (None, Some(p)) => super::relay_part::market(core, deal, p.qty, false).await,
        },
        Pick::There(to, _) => {
            let then = vals.into_iter().find(|x| x.0 == to).and_then(|x| x.3.leg.then);
            relay_to(core, deal, to, true, then).await
        }
    }
}

/// Перегон на выбранную площадку и сразу продажа там по рынку кнопкой. Принимает: ядро, сделку, цель, продавать ли здесь при отказе вывода, сделку со снимком валют, с которым цель посчитана
/// (None — валюта одна). Ошибок нет.
pub(super) async fn relay_to(core: &Core, mut deal: Deal, to: VenueId, sell_here_on_refusal: bool, then: Option<Box<Deal>>) {
    let (from, a) = (
        deal.at.clone(),
        deal.relay_route
            .as_ref()
            .map(|r| &r.asset)
            .unwrap_or_else(|| deal.held_asset())
            .clone(),
    );
    // Решение 185: сделка без счёта DEX перегоняется на DEX кошельком строки биржи, где монета, — счёт до перевода.
    if deal.dex_account.is_none()
        && let Ok(Some(acc)) = super::dex_account::for_relay(core, &deal, &to)
    {
        deal.note(format!(
            "Перегон на DEX — кошелёк {} (строка {} в маппинге)",
            acc.0, from.0
        ));
        deal.dex_account = Some(acc);
    }
    super::deal_cash::went(&mut deal, then.as_deref()); // Решение 770: K и пара цели — те, по которым её посчитали, той же записью, что и перевод.
    drop(then);
    deal.step = Step::Transfer;
    // Решение 413 (повторное ревью, С-1): получатель перегона — для распределения долей на его счёте.
    deal.transit_to = Some(to.clone());
    if deal.relay_route.is_some()
        && let Err(e) = super::persist::save_deal(&core.inner.deps.db, &deal).await
    {
        deal.transit_to = None;
        deal.relay_route = None;
        return super::manual_price_exec::stop(core, deal, &format!("Маршрут не сохранён: {e}"))
            .await;
    }
    super::ledger::save(core, &deal).await;
    let price = super::deal_cash::buy_price(&deal).unwrap_or_default();
    let mut gas = Vec::new();
    let res = match &deal.relay_route {
        Some(r) => {
            super::transfers::send_route(
                core,
                &deal.id,
                r,
                super::recovery_route::Policy::Manual,
                deal.qty,
                &mut gas,
            )
            .await
        }
        None => {
            super::transfers::send_trade(core, &deal.id, (&from, &to), &a, deal.qty, &mut gas).await
        }
    };
    // Решение 236, дополнение: газ неудачных переводов из кошелька DEX (откат, отмена) — в затраты сделки.
    super::deal_gas::charge(core, &mut deal, &from, &mut gas).await;
    // Решение 413 (третье ревью, М-2): вывода не было (исход известен) — сделка не в пути.
    if matches!(&res, Err(e) if !e.outcome_unknown()) {
        deal.transit_to = None;
        deal.relay_route = None;
    }
    match res {
        Ok((sent, credited, chain)) => {
            if let Some(line) = chain {
                deal.note(line);
            }
            if deal.relay_route.take().is_some() && a != *deal.held_asset() {
                deal.position_asset = Some(Box::new(a.clone()));
            }
            super::fills::transfer(core, &mut deal, &sent, &credited, &to, price).await;
            if deal.position_asset.is_some()
                && let Err(e) = super::persist::save_deal(&core.inner.deps.db, &deal).await
            {
                return super::manual_price_exec::stop(
                    core,
                    deal,
                    &format!("Зачисление подтверждено, запись позиции: {e}"),
                )
                .await;
            }
            deal.relays += 1;
            let tg = hu::Msg::new(hu::INFO, "Монета перегнана кнопкой «Продать и перегнать»")
                .line(format!(
                    "{} {} {}",
                    hu::qty(deal.qty),
                    a.ticker,
                    hu::route(&from.0, &to.0)
                ))
                .kv(
                    "Дальше",
                    "продажа там по рынку, затем USDT — на площадку покупки",
                )
                .id(&deal.id)
                .render();
            core.inner
                .deps
                .notify("stuck.relayed", Some(&to.0), &tg)
                .await;
            deal.step = Step::Selling;
            super::ledger::save(core, &deal).await;
            super::sell::market(core, deal, BUTTON).await
        }
        Err(e) if e.outcome_unknown() => {
            let text = format!("перегон не состоялся, исход неизвестен: {e} — проверьте вручную");
            super::ledger::finish(core, &mut deal, Step::Halted, &text).await;
            super::manual_outcome::failed(core, &deal, BUTTON, &text).await;
        }
        Err(e) => {
            super::withdraw_refused::mark_at(core, &mut deal, &from, &e);
            // Решение 253 (г): отказ запоминается по паре «монета + биржа» — новые входы с неё закрыты.
            let asset = a.clone();
            super::withdraw_block::close(core, &deal.id, &asset, &from, &e).await;
            let why = format!("перегон на {} не состоялся: {e}", to.0);
            if sell_here_on_refusal {
                here_after(core, deal, &why).await
            } else {
                super::manual_price_exec::stop(core, deal, &why).await
            }
        }
    }
}

/// Перевод не состоялся (исход известен): монеты на месте — продажа здесь кнопкой; нет — сделка остановлена.
/// Принимает: ядро, сделку, причину. Ошибок нет.
async fn here_after(core: &Core, mut deal: Deal, why: &str) {
    let (at, a) = (deal.at.clone(), deal.held_asset().clone());
    let hand = super::manual_halted::on_hand(core, &deal, &at, &a, deal.qty).await;
    match super::relay_here::place(why, hand) {
        super::relay_here::Place::SellHere(q, note) => {
            super::manual_halted::set_qty(&mut deal, q, note);
            deal.step = Step::Selling;
            deal.note(format!("{why} — продажа здесь по рынку кнопкой"));
            super::ledger::save(core, &deal).await;
            super::sell::market(core, deal, BUTTON).await
        }
        super::relay_here::Place::Halt(text) => {
            super::ledger::finish(core, &mut deal, Step::Halted, &text).await;
            super::manual_outcome::failed(core, &deal, BUTTON, &text).await;
        }
    }
}
