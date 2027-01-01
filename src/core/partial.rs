//! Файл: core/partial.rs
//! Что делает: частичная покупка (решение 48) — обычным полным расчётом со всеми затратами сравниваются
//! два итога сделки: «довезти и продать, как задумано» (costs.rs на фактический объём, с фактической ценой покупки) и
//! «продать обратно на площадке покупки» (trade_ops::sell_quote). Выбирается больший итог (оба в минусе — меньший
//! убыток). Режим застрявшей монеты здесь не включается. Решение 240: контекст — DirCtx::build_held (сделка уже идёт).
//! Решение 464 (t238, ревью): «довезти» не проигрывает «продать на A» из-за нашей же продажи монеты на B (ордер в
//! полёте — ждём его итога; исход продажи другой сделки неизвестен — ждём её разбора, строка в хронологии) —
//! только при этой причине отказа (sale_marks::MARK); прочие отказы — прежний выбор. Ожидание разбора — уведомление
//! deal.partial_waits_review. Решение 588: пока сделка ждёт, на ней кнопки «Продать на бирже сейчас» и «Беру на себя»
//! (manual_own/partial_wait.rs): ответ человека кончает ожидание — ни один путь не выбирается (Neither), сделка
//! остановлена, дальше её ведёт команда кнопки. Без нажатия выбор прежний.
//! Кто вызывает: core/executor.rs.
//! От чего зависит: dirctx.rs, costs.rs, trade_ops.rs, deal.rs, sale_marks.rs, ride_cross.rs (held).
//! Настройки: через costs.rs и dirctx.rs.
//!
//! Довоз — с остатка deal.qty после комиссий; понесённые расходы и выручка обоих путей — из учёта (deal.result_if).

use rust_decimal::Decimal;

use crate::core::types::Side;
use crate::gateway::contract::{LocalSellOrder, LocalSellRules};

use super::deal::Deal;
use super::engine::Core;
use super::manual_own::partial_wait::{self as human, Kind, Press, Waiting};

/// Что делать с купленным частично.
#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    /// Довезти до B и продать — ожидаемый итог сделки в котируемой монете сделки (USDT в BSC).
    Deliver(Decimal),
    /// Продать на A — ожидаемый итог сделки в котируемой монете сделки (USDT в BSC).
    SellBack(Decimal),
    /// Ни один путь не считается — причины обоих.
    Neither(String),
}

/// Итог «довезти» (расчёт на фактический объём). Решение 464 (t238, ревью): отказ ИЗ-ЗА НАШЕЙ продажи этой монеты на
/// площадке продажи (по причине — метка sale_marks::MARK в тексте отказа ride_settled.rs / sale_marks.rs) — не повод
/// продавать на A: ордер в полёте или кончился за время расчёта — ждём его конца и считаем снова; исход продажи другой
/// сделки неизвестен — ждём разбора той сделки (строка «ждём разбора сделки Z» — в хронологию). Другой отказ — прежний
/// выбор. Принимает: ядро, сделку. Возвращает: итог «довезти» или причину отказа. Ошибки: решение человека (588) — текст.
async fn deliver_value(core: &Core, deal: &mut Deal) -> Result<Result<Decimal, String>, String> {
    // Решение 770: в валюте сети, как затраты и выручка расчёта.
    let Some(buy_avg) = super::deal_cash::buy_price(deal) else {
        return Ok(Err("нет факта покупки".into()));
    };
    let src = super::costs::Live { core, src: None };
    let (v, a) = (deal.direction.sell_on.clone(), deal.direction.asset.clone());
    let (mut wait, mut noted): (Option<Waiting>, Option<String>) = (None, None);
    loop {
        // Будильник — до расчёта: конец ордера или снятие блокировки во время расчёта не теряются.
        let wake = core.inner.sales.done.notified();
        let r = match super::dirctx::DirCtx::build_held(core, deal) {
            Ok(mut cx) => {
                // Решение 770: объём уже куплен — обмен выручки на кошельке спрашивают на её сумму, а не на верхний объём подбора: там цена хуже настоящей.
                if let Some(routes) = &mut cx.cash {
                    routes.wallet = super::cash_route_cost::Wallet::last();
                }
                // Решение 594: отказ сдвига от чужих монет «довезти» не закрывает — монета уже куплена.
                let work = super::costs::held_value(&cx, deal.qty, buy_avg, &src);
                let (value, cut) = super::ride_cross::held(work).await;
                if let Some(why) = cut {
                    deal.note(format!(
                        "Частичная покупка: сдвиг цены от своих идущих продаж других монет не применён — {why}; \
                         «довезти» посчитано по пулам как есть (решение 594)"
                    ));
                }
                value
                    .map(|value| deal.result_if(value))
                    .map_err(|e| e.to_string())
            }
            Err(e) => Err(e),
        };
        let e = match r {
            Ok(x) => return leave(deal, wait).map_or(Ok(Ok(x)), Err),
            Err(e) => e,
        };
        if !e.contains(super::sale_marks::MARK) {
            return leave(deal, wait).map_or(Ok(Err(e)), Err);
        }
        // По монете, а не по паре (решение 770): неизвестно, сколько монет ушло со счёта, а он у пар один — и расчёт отказывает так же (ride_settled.rs unsure).
        if let Some(id) = super::sale_marks::unsure_of(core, &v, &a) {
            let new = noted.as_deref() != Some(id.as_str());
            if new {
                deal.note(format!(
                    "Частичная покупка: «довезти» ждёт разбора сделки {id} — исход её продажи {} на {} неизвестен \
                     (решение 464)",
                    a.ticker, v.0
                ));
                super::ledger::save(core, deal).await;
            }
            // Кнопки — после записи сделки: нажатие не должно застать в базе сделку без этого ожидания (588).
            let w = wait.get_or_insert_with(|| human::open(core, deal, &id));
            w.retarget(&id);
            if new {
                // Ревью t238: монета частичной покупки лежит без хеджа — человеку сразу (уведомления не держат сделку).
                core.inner.deps.notify(WAITS, Some(&deal.direction.buy_on.0), &waits_text(deal, &id)).await;
                noted = Some(id);
            }
            if human::pause(w, wake).await.is_some()
                && let Some(why) = leave(deal, wait.take())
            {
                return Err(why);
            }
            continue;
        }
        // Нажатие во время расчёта — ответ забирает leave (здесь и перед каждым выходом выше).
        if let Some(why) = leave(deal, wait.take()) {
            return Err(why);
        }
        // Ордер в полёте — ждём итога; кончился за время расчёта — сразу считаем снова. Ордер в другой паре расчёту не мешал (ride_settled.rs in_flight) — его не ждём.
        if super::sale_marks::busy_in(core, &v, &a, Some(&deal.direction.sell_cash)) {
            wake.await;
        }
    }
}

/// Конец ожидания (588): ответ человека словами — причина остановки; None — не было. «Беру на себя» — отметка taken_value.rs.
fn leave(deal: &mut Deal, wait: Option<Waiting>) -> Option<String> {
    let wait = wait?;
    let z = wait.target();
    let Press { kind, who } = wait.close()?;
    deal.taken_unpriced = kind == Kind::Take;
    let what = match kind {
        Kind::Sell => "Продать на бирже сейчас",
        Kind::Take => "Беру на себя",
    };
    Some(format!("решение человека: «{what}» ({who}), ожидание разбора сделки {z} закончено"))
}

/// Событие уведомления: «довезти» частичной покупки ждёт разбора сделки с неизвестным исходом продажи.
pub const WAITS: &str = "deal.partial_waits_review";

/// Текст уведомления WAITS для человека. Принимает: сделку, ID сделки, которую ждём. Ошибок нет.
pub fn waits_text(deal: &Deal, z: &str) -> String {
    let (id, q, d) = (&deal.id, deal.qty, &deal.direction);
    let (t, a, b) = (&d.asset.ticker, &d.buy_on.0, &d.sell_on.0);
    format!(
        "Сделка {id} (частичная покупка: {q} {t} на {a}) ждёт разбора сделки {z}: исход её продажи {t} на {b} \
         неизвестен. Пока {z} не разобрана, монеты {id} не везутся и не продаются. Разберите {z} — «Ручное \
         управление»: «Продать сейчас», «Продано вручную» или «Беру на себя»; ожидание {id} закончится само. Не ждать — \
         кнопки самой {id} там же: «Продать на бирже сейчас» или «Беру на себя»"
    )
}

/// Выбор пути. Принимает: ядро, сделку после частичной покупки. Возвращает: Choice. Ошибок нет.
pub async fn choose(core: &Core, deal: &mut Deal) -> Choice {
    let deliver = match Box::pin(deliver_value(core, deal)).await {
        Ok(v) => v,
        Err(why) => return Choice::Neither(why),
    };
    let deal = &*deal;
    // Решение 220: котировка продажи на A — кошельком сделки (им пойдёт продажа). Решение 770: в паре покупки, а число — в валюте сети, по курсам сделки.
    let unit = super::cash_rate::unit_of_deal(core, deal);
    let back = match super::dex_account::of(core, deal) {
        // Решение 751: выбор — по обычному стакану, как раньше: у продажи обратно порога убытка нет.
        Ok(acc) => super::deep_book_rule::off(super::trade_ops::sell_quote_unit(core, acc.as_ref(), &deal.direction.buy_on, &deal.direction.asset, &deal.direction.buy_cash, deal.qty, None, None, unit.as_ref()))
        .await
        .map(|(adapter, (v, _, book))| {
            let rules =
                move || adapter.local_sell_rules(&|| local_sell_order(core, deal, book.as_ref()));
            (deal.result_if(v), rules)
        })
        .map_err(|e| e.message),
        Err(e) => Err(e),
    };
    choose_quoted(deliver, back)
}

/// Выбор по чистым итогам двух котировок. Правила проверяются только если исходный выбор — продажа на A.
pub fn choose_quoted(
    deliver: Result<Decimal, String>,
    back: Result<(Decimal, impl FnOnce() -> LocalSellRules), String>,
) -> Choice {
    let reason = match back {
        Ok((b, rules)) => {
            if let Ok(d) = &deliver
                && *d >= b
            {
                return Choice::Deliver(*d);
            }
            match rules() {
                LocalSellRules::Rejected(reason) => reason,
                LocalSellRules::Passed | LocalSellRules::Unknown => return Choice::SellBack(b),
            }
        }
        Err(reason) => reason,
    };
    match deliver {
        Ok(d) => Choice::Deliver(d),
        Err(d) => Choice::Neither(format!("довезти: {d}; продать на A: {reason}")),
    }
}

/// Проверка выбранной продажи по тому же снимку (глубина на весь deal.qty уже есть), без новых котировок. Худший уровень
/// — до округления количества, как в trade_seen.
fn local_sell_order(
    core: &Core,
    deal: &Deal,
    book: Option<&super::exec_book::Book>,
) -> Option<LocalSellOrder> {
    let venue = &deal.direction.buy_on;
    let book = book?;
    let snapshot = book.snap.own()?;
    let on = super::venue_ticker::on_venue(core, &deal.direction.asset, venue);
    if snapshot.raw().asset.ticker != on.ticker {
        return None;
    }
    let best_bid = snapshot.best(Side::Sell)?;
    let worst = super::worst::worst_of(venue, book, Side::Sell, deal.qty).ok()?;
    let cash = &deal.direction.buy_cash;
    Some(super::ask::local_order(on, cash, deal.qty, worst.price, best_bid))
}
