//! Файл: core/proceeds_wait.rs
//! Что делает: решение 770, П8.1 — сделка, у которой монеты проданы, а для выручки (или вложенного) нет K, закрывается сама, когда K валюты
//! появился. Остановил такую сделку ledger.rs finish_paused и записал причину закрытия (Deal.cash.closing).
//! - событие, а не таймер: новый K биржи или число человека (cash_rate_job.rs publish), запуск бота — тот же вызов после подъёма сохранённых K,
//!   и сама остановка — K мог прийти, пока сделка сохранялась;
//! - закрытие — обычное (ledger::finish): сумма переводится один раз (proceeds_ledger.rs reprice), итог, день, возврат выручки, уведомление;
//!   записанный в снимок K не меняется. K и теперь нет — сделка ждёт дальше, её не трогают;
//! - сделка с монетами (или взятая человеком), чья часть выручки ждала K, не закрывается: в итог дня возвращается её оценка (revalue; П5.2);
//! - захват — под замком учёта (claim::take_empty): человек нажал «Продано вручную» раньше — закрывает он; второй раз сделка не закроется.
//!
//! - пауза направления не ставится: её поставила остановка (критик П8.1, О2);
//! - sums — записанная выручка словами: карточка её показывает, а «Продано вручную» принимает только 0 — иначе она вошла бы дважды (О1).
//!
//! Списка валют нет ни у одной биржи — вызова нет. Сделку с монетами, взятую человеком и старую запись без снимка валют не трогает.
//! Кто вызывает: cash_rate_job.rs, ledger.rs (wake); manual_feed.rs, manual_own/{sold, sold_text}.rs (sums, advice). От чего зависит: unsettled.rs (незаконченные сделки), manual_own/claim.rs, proceeds_ledger.rs,
//! ledger.rs, sell_slip.rs, manual.rs (экран), daily.rs (record_stop), manual_own/taken_value.rs.
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::manual_own::claim;

/// Ждёт ли сделка только K: остановлена при закрытии, монет нет. Ошибок нет.
fn waits(d: &Deal) -> bool {
    d.step == Step::Halted && claim::coins(d) <= Decimal::ZERO && d.cash.as_ref().is_some_and(|c| c.closing.is_some())
}

/// Выручка сделки, ждущей K: «100 USDC на Poloniex». None — сделка его не ждёт. Ошибок нет.
pub fn sums(d: &Deal) -> Option<String> {
    let one = |p: &super::proceeds_ledger::CashPart| {
        format!("{} на {}", crate::notify::human::amount(p.raw, &p.quote), crate::notify::human::venue(&p.venue.0))
    };
    waits(d).then(|| d.cash_parts.iter().map(one).collect::<Vec<_>>().join(", "))
}

/// Что сделать человеку, если K сам не придёт: список валют у биржи убран, а K взять неоткуда (cash_rate_job.rs назвал причину) или его уже никто не ищет:
/// сделку, взятую человеком, бот не ведёт. Число тоже не вписать: валюта должна быть в списке. None — K есть, придёт сам или сделка его не ждёт. Ошибок нет.
pub fn advice(core: &Core, d: &Deal) -> Option<String> {
    let cash = d.cash.as_ref().filter(|_| matches!(d.step, Step::Halted | Step::TakenOver))?;
    let sold = d.cash_parts.iter().filter(|p| p.unpriced > Decimal::ZERO).map(|p| (&p.venue, p.quote.as_str()));
    let bought = (cash.unpriced > Decimal::ZERO).then_some((&d.direction.buy_on, cash.buy.as_str()));
    let (rates, whys) = (core.inner.cash_rates.all(), core.inner.cash_rates.whys());
    let stuck = |(v, cur): &(&super::types::VenueId, &str)| {
        !crate::settings::venue_quotes::is_set(&core.inner.deps.settings, &v.0)
            && !rates.get(*v).is_some_and(|m| m.contains_key(*cur))
            && (whys.contains_key(&(v.0.clone(), cur.to_string())) || !super::quotes::need_k(core, v).iter().any(|c| c == cur))
    };
    let (v, cur) = sold.chain(bought).find(stuck)?;
    Some(format!("верните {cur} в список валют {} и задайте K", crate::notify::human::venue(&v.0)))
}

/// Что делает: закрывает своими задачами сделки, ждавшие K, который уже есть. Не ждёт их. Принимает: ядро. Ошибок нет.
pub(in crate::core) fn wake(core: &Core) {
    let ids = super::unsettled::ids(core);
    let found: Vec<Deal> = {
        let deals = lk(&core.inner.deals);
        ids.iter().filter_map(|id| deals.get(id)).filter(|d| waits(d)).cloned().collect()
    };
    for mut d in found {
        super::proceeds_ledger::reprice(core, &mut d);
        if super::proceeds_ledger::has_unpriced(&d) {
            continue;
        }
        let core = core.clone();
        // Тип задачи назван: закрытие само зовёт wake.
        let job: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move { close(&core, &d.id).await });
        tokio::spawn(job);
    }
    let day: Vec<String> = lk(&core.inner.risk).day.waits_k.iter().cloned().collect();
    for id in day {
        let core = core.clone();
        tokio::spawn(async move { revalue(&core, &id).await });
    }
}

/// Что делает: K пришёл, а сделка закрыться сама не может — в ней монеты или её взял человек: выручка переводится, в итог дня идёт её обычная оценка.
/// Котировка — до записи; за это время сделку продали, взяли или вернули боту — не пишется ничего: её итог даст закрытие. Проверка и запись — вместе, под
/// замком итога дня (daily.rs record_waited). Принимает: ядро, ID. Ошибок нет.
async fn revalue(core: &Core, id: &str) {
    let Some(was) = lk(&core.inner.deals).get(id).cloned() else { return };
    let mut x = was.clone();
    super::proceeds_ledger::reprice(core, &mut x);
    if waits(&was) || !matches!(was.step, Step::Halted | Step::TakenOver) || super::proceeds_ledger::has_unpriced(&x) {
        return;
    }
    let est = super::manual_own::taken_value::estimate(core, &x).await;
    let (notes, booked) = (was.timeline.len(), was.day_book.len());
    let same = |d: &Deal| d.step == was.step && d.qty == was.qty && d.cash == was.cash && d.cash_parts == was.cash_parts;
    let keep = |x: &Deal| {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(id).filter(|d| same(d)) else { return false };
        // «Вернуть боту» берёт сделку из записи «Беру на себя»: её уже забрали — итог даст новая сделка.
        let mut holdings = lk(&core.inner.holdings);
        let mut held = holdings.values_mut().filter(|(h, _)| h.deal_id == id).peekable();
        if was.step == Step::TakenOver && held.peek().is_none() {
            return false;
        }
        // Только эти поля: остальное за время котировки мог поправить другой.
        (d.cash, d.cash_parts, d.invested, d.proceeds) = (x.cash.clone(), x.cash_parts.clone(), x.invested, x.proceeds);
        (d.provisional_usd, d.duty_halted_pnl_usdt) = (x.provisional_usd, x.duty_halted_pnl_usdt);
        d.timeline.extend_from_slice(&x.timeline[notes..]);
        d.day_book.extend_from_slice(&x.day_book[booked..]);
        held.for_each(|(_, old)| old.clone_from(d));
        true
    };
    let Some(trip) = super::daily::record_waited(core, &mut x, est, keep).await else { return };
    super::ledger::save_now(core, id).await;
    super::manual::persist(core).await;
    super::manual::publish(core);
    super::daily_commit::announce(core, &trip).await;
}

/// Закрывает одну сделку. Ошибок нет: её уже закрыл или взял человек — ничего.
async fn close(core: &Core, id: &str) {
    let Some(mut deal) = claim::take_empty(core, id) else {
        return;
    };
    let was = deal.cash.as_ref().and_then(|c| c.closing.clone()).unwrap_or_default();
    super::ledger::finish_paused(core, &mut deal, Step::Closed, &format!("{was}; K валюты получен"), false).await;
    super::manual::publish(core);
    super::sell_slip::after_close(core, &deal).await;
}
