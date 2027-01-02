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
//! Решение 771: сделка, которая ждала разбора чужой (сколько угодно), перед «довезти» один раз смотрит в справочник сетей ядра, не закрылись ли за это время вывод монеты на A и ввод на B
//! (shut, без запросов). Закрыты, записи больше нет или она устарела — «довезти» нет, а «продать на A» — в пределах stuck.relay_max_loss_pct, иначе решает человек. Не ждавшая и ждавшая только ордер в полёте — без проверки.
//! Кто вызывает: core/executor.rs.
//! От чего зависит: dirctx.rs, costs.rs, trade_ops.rs, deal.rs, sale_marks.rs, ride_cross.rs (held), cash_route_sale.rs (held), relay_here.rs (decide), sell.rs (profitable), sell_pair.rs (better).
//! Настройки: через costs.rs и dirctx.rs; stuck.relay_max_loss_pct (решение 771).
//!
//! Довоз — с остатка deal.qty после комиссий; понесённые расходы и выручка обоих путей — из учёта (deal.result_if).

use rust_decimal::Decimal;

use crate::core::types::{CoinNetworkInfo, Direction, Side};
use crate::gateway::contract::{LocalSellOrder, LocalSellRules};
use crate::settings::read::At;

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
async fn deliver_value(core: &Core, deal: &mut Deal) -> Result<Result<Decimal, No>, String> {
    // Решение 770: в валюте сети, как затраты и выручка расчёта.
    let Some(buy_avg) = super::deal_cash::buy_price(deal) else {
        return Ok(Err(No::Other("нет факта покупки".into())));
    };
    let src = super::costs::Live { core, src: None };
    let (v, a) = (deal.direction.sell_on.clone(), deal.direction.asset.clone());
    let (mut wait, mut noted): (Option<Waiting>, Option<String>) = (None, None);
    // Решение 771: ждала ли сделка разбора чужой.
    let mut waited = false;
    loop {
        // Будильник — до расчёта: конец ордера или снятие блокировки во время расчёта не теряются.
        let wake = core.inner.sales.done.notified();
        let r = match super::dirctx::DirCtx::build_held(core, deal) {
            Ok(cx) => {
                let cx = super::cash_route_sale::held(cx, deal);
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
        if !r.as_ref().is_err_and(|e| e.contains(super::sale_marks::MARK)) {
            // И когда расчёт отказал: биржа снимает монету с торгов — закрыт ввод и нет цены, причина одна.
            let shut = if waited { shut(core, &deal.direction) } else { None };
            if let Some(why) = leave(deal, wait) {
                return Err(why);
            }
            let Some(why) = shut else { return Ok(r.map_err(No::Other)) };
            deal.note(format!("Частичная покупка: пока сделка ждала разбора — {why}; «довезти» нельзя (решение 771)"));
            return Ok(Err(No::Shut(why)));
        }
        // По монете, а не по паре (решение 770): неизвестно, сколько монет ушло со счёта, а он у пар один. Расчёт отказывает тоже по монете (ride_settled.rs unsure): ожидание по паре не нашло бы, кого ждать, — круг без остановки.
        if let Some(id) = super::sale_marks::unsure_of(core, &v, &a) {
            waited = true;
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

/// Почему «довезти» нельзя.
enum No {
    /// Вывод монеты на A или ввод на B закрылся, пока сделка ждала (решение 771).
    Shut(String),
    Other(String),
}

/// Решение 771: закрыт ли вывод монеты на A или ввод на B — по справочнику сетей в памяти ядра, по сети и адресу монеты, как перед покупкой (precheck.rs transfer_open), но без запроса.
/// Перед покупкой запись была: её больше нет или она старше venue.networks_stale_s — открытым не считается. Возвращает: что не так и где; None — открыто или сторона DEX. Ошибок нет.
fn shut(core: &Core, d: &Direction) -> Option<String> {
    let all = super::engine::rd(&core.inner.networks);
    [(&d.buy_on, true), (&d.sell_on, false)].into_iter().filter(|(v, _)| !super::daily_venue::is_dex(core, &v.0)).find_map(|(v, out)| {
        let on = super::venue_ticker::ticker_on(core, &d.asset, v);
        let mine = |i: &&CoinNetworkInfo| i.asset.ticker == on && i.asset.contract.is_some() && i.asset.contract == d.asset.contract && i.asset.chain == d.asset.chain;
        let Some(row) = all.get(v).and_then(|rows| rows.iter().find(mine)) else {
            return Some(format!("{}: записи сети {} в справочнике больше нет", v.0, d.asset.ticker));
        };
        if !(if out { row.withdraw_enabled } else { row.deposit_enabled }) {
            return Some(format!("{}: {} {} закрыт", v.0, if out { "вывод" } else { "ввод" }, d.asset.ticker));
        }
        super::dirctx_venue::fresh(core, row).err()
    })
}

/// Решение 771: «довезти» закрылось за время ожидания — продажа на A по той же формуле и порогу, что у застрявшей монеты (relay_here.rs): не в минус — можно, убыток — в пределах порога.
/// Возвращает: почему продажу решает человек; None — можно продавать. Ошибок нет.
fn too_dear(core: &Core, deal: &Deal, value: Decimal, why: &str) -> Option<String> {
    use super::relay_here::{Here, SETTING, decide};
    if super::sell::profitable(deal, value) {
        return None;
    }
    let max = core.inner.deps.settings.decimal(SETTING, At::default()).map_err(|e| e.message);
    match decide(deal, &format!("довезти: {why}; продажа на A"), max, Ok(value)) {
        Here::Market(_) => None,
        Here::Alert { why, .. } => Some(why),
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
    let mut value = None;
    let back = match super::dex_account::of(core, deal) {
        // Решение 751: выбор — по обычному стакану, как раньше: у продажи обратно порога убытка нет.
        Ok(acc) => super::deep_book_rule::off(super::trade_ops::sell_quote_unit(core, acc.as_ref(), &deal.direction.buy_on, &deal.direction.asset, &deal.direction.buy_cash, deal.qty, None, None, unit.as_ref()))
        .await
        .map(|(adapter, got)| {
            // Решение 770: на A монету могут брать и в другой валюте — ордер пойдёт туда, где останется больше (sell_pair.rs).
            let locked = super::cash_route::LOCKED || deal.at != deal.direction.buy_on;
            let (v, q, book) = super::sell_pair::better(core, deal, &deal.direction.buy_cash, got, locked);
            let cash = super::sell_for::pair(deal, &q);
            value = Some(v);
            let rules =
                move || adapter.local_sell_rules(&|| local_sell_order(core, deal, book.as_ref(), &cash));
            (deal.result_if(v), rules)
        })
        .map_err(|e| e.message),
        Err(e) => Err(e),
    };
    if let (Err(No::Shut(why)), Some(value)) = (&deliver, value)
        && let Some(why) = too_dear(core, deal, value, why)
    {
        return Choice::Neither(why);
    }
    let deliver = deliver.map_err(|(No::Shut(why) | No::Other(why))| why);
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
    cash: &crate::core::types::Cash,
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
    Some(super::ask::local_order(on, cash, deal.qty, worst.price, best_bid))
}
