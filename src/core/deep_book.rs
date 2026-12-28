//! Файл: core/deep_book.rs
//! Что делает: решение 751 (Тигран 28.12.2026: «при продаже, если возникла проблема, смотреть весь стакан», все биржи; живая WKC
//! на MEXC: 20 строк — 15,76 из 28,58 млрд монет, остаток посчитан нулём, сделка остановлена) — продаже не хватило обычного
//! стакана → один запрос самого полного стакана биржи, дальше котировка, порог и первый ордер — по нему.
//! • enough — единственная развилка: хватает строк — тот же стакан, ни запроса, ни ожидания; не хватает — память или запрос;
//!   берётся, только если монет в нём больше; два стакана не склеиваются. Отказ, 429, негодный снимок — обычный стакан, как раньше.
//! • Не берут его: расчёт для сигнала и карточки (patience::is_calc), выбор «довезти / продать на A» (off), покупка (сюда не ходит).
//! • guard — без цены порога автомат по самому полному стакану не продаёт: решает человек. Рыночный ордер 268 — как был.
//! • forget — после нашего ордера снимок не берётся: наши строки съедены.
//! Кто вызывает: core/trade_ops.rs, core/relay_part.rs, core/relay_part_target.rs, core/return_depth.rs, core/sale_preview.rs,
//! core/sell_band.rs, core/partial.rs (off).
//! От чего зависит: deep_book_mem.rs, deep_book_text.rs, exec_book.rs, exec_book_fail.rs (window), risk_count.rs, шлюз
//! (deeper, quote_deep, patience).
//! Настройки: своих нет; venue.book_stale_ms, exec.rest_book_retry_ms / venue.rate_limit_pause_ms, stuck.mode.

use std::future::Future;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;

use crate::core::types::{Asset, Remeasure, Side, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::deep_book::Deeper;
use crate::gateway::errors::ErrorCode;
use crate::gateway::patience;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::deep_book_mem::{Look, Slot, View, Want, coins, next};
use super::engine::{Core, lk};
use super::exec_book::Book;
use super::op_error::OpError;

tokio::task_local! {
    static OFF: ();
}

/// Работа без самого полного стакана. Принимает: работу. Возвращает: её итог. Ошибок нет.
pub async fn off<F: Future>(work: F) -> F::Output {
    OFF.scope((), work).await
}

/// Хватает ли строк на количество. Только память. Ошибок нет.
fn fits(b: &Book, qty: Decimal) -> bool {
    b.snap.book().is_none_or(|x| coins(x) >= qty)
}

/// Что делает: стакан для продажи `qty` монет — обычный (exec_book::book), а не хватило — самый полный. Принимает: ядро, биржу,
/// монету ядра, количество. Возвращает: Book. Ошибки: как у exec_book::book.
pub(super) async fn book(core: &Core, v: &VenueId, a: &Asset, qty: Decimal) -> Result<Book, OpError> {
    let first = super::exec_book::book(core, v, a, Side::Sell).await?;
    Ok(enough(core, v, a, qty, first, super::risk_count::is_manual()).await)
}

/// Что делает: лучший стакан для продажи (шапка). Принимает: ядро, биржу, монету ядра, количество, обычный стакан, нажал ли
/// человек. Возвращает: самый полный, если монет в нём больше, иначе тот же. Ошибок нет: сбой — в журнал и в текст причины.
pub(super) async fn enough(core: &Core, v: &VenueId, a: &Asset, qty: Decimal, first: Book, manual: bool) -> Book {
    if fits(&first, qty) || patience::is_calc() || OFF.try_with(|_| ()).is_ok() {
        return first;
    }
    // В куче: путь продажи чувствителен к стеку (решение 389).
    Box::pin(deeper(core, v, a, qty, first, manual)).await
}

/// Тело enough при нехватке.
async fn deeper(core: &Core, v: &VenueId, a: &Asset, qty: Decimal, first: Book, manual: bool) -> Book {
    let on = super::venue_ticker::on_venue(core, a, v);
    let key = (v.clone(), on.ticker.clone());
    let (Ok(x), Some(rows)) = (core.inner.deps.gw.get(v).await, first.snap.book().map(|b| b.bids.len())) else {
        return first;
    };
    let mut view = View { rows, ..View::default() };
    let steps = match x.deeper(rows, first.rest) {
        Deeper::Ask(steps) => steps,
        end => {
            view.whole = end == Deeper::Whole;
            slot(core, &key, |s| s.view = Some(view));
            return first;
        }
    };
    // Нет локальных данных (ставки комиссии) — HTTP не отправляется, как у exec_book.rs.
    if let Err(e) = x.rest_book_prerequisite(&on) {
        view.why = Some(format!("самый полный стакан не запрошен: {}", e.message));
        slot(core, &key, |s| s.view = Some(view));
        return first;
    }
    let flight = lk(&core.inner.deep_books).flights.entry(key.clone()).or_default().clone();
    let _one = flight.lock().await;
    let (stale, fail) = windows(core, v);
    let mode = core.inner.deps.settings.text("stuck.mode", At::default());
    let rare = mode.is_ok_and(|m| m == "wait");
    let mut best = first.clone();
    // Ступеней не больше списка; ответ, обогнанный нашим ордером, — одна попытка заново.
    for _ in 0..=steps.len() {
        let look = match first.snap.book() {
            Some(b) => {
                let w = Want { first: b, qty, steps, stale, fail, rare, manual };
                slot(core, &key, |s| s.look(&w, Instant::now()))
            }
            None => return first,
        };
        let (epoch, rows) = match look {
            Look::Use(snap) => {
                best = better(best, snap);
                break;
            }
            Look::Keep(why) => {
                view.why = Some(why);
                break;
            }
            Look::Ask(epoch, rows) => (epoch, rows),
        };
        let (at, mut done) = (Instant::now(), true);
        // exec_scope — путь сделки: без него MEXC поставил бы запрос в фоновую очередь веса.
        let text = match patience::exec_scope(x.quote_deep(&on, Side::Sell, rows)).await {
            Ok(snap) => {
                done = next(&snap, steps, qty).is_none();
                let text = format!("для продажи {qty} {} взят самый полный стакан: {}", a.ticker, snap.describe());
                let base = first.snap.book();
                if !slot(core, &key, |s| base.is_some_and(|b| s.put(epoch, &snap, at, b, qty))) {
                    view.why = Some("пока ждали ответ, ушёл наш ордер".into());
                    continue;
                }
                view.why = None;
                best = better(best, snap);
                text
            }
            Err(e) => {
                let why = format!("самый полный стакан ({rows} строк) не получен: {}", e.message);
                view.why = Some(why.clone());
                slot(core, &key, |s| s.failed(Instant::now(), e.code == ErrorCode::RateLimited, why.clone()));
                format!("{why} — продажа {qty} {} считается по обычному, следующий запрос через {} мс", a.ticker, fail.as_millis())
            }
        };
        let level = if view.why.is_some() { Level::Warn } else { Level::Info };
        core.inner.deps.log(level, "core.deep_book", Some(&v.0), format!("{}: {text}", v.0), None).await;
        if done {
            break;
        }
    }
    if let (Some(asked), Some(b)) = (best.snap.asked(), best.snap.book()) {
        view = View { rows: b.bids.len(), asked: Some(asked.rows), whole: asked.whole, why: view.why };
    }
    slot(core, &key, |s| s.view = Some(view));
    best
}

/// Самый полный, если монет в нём больше. Ошибок нет.
fn better(old: Book, snap: crate::gateway::frozen::QuoteSnapshot) -> Book {
    let sum = |s: &crate::gateway::frozen::QuoteSnapshot| s.book().map(coins).unwrap_or_default();
    if sum(&snap) > sum(&old.snap) { Book { snap, rest: true } } else { old }
}

/// Работа с памятью ключа под замком. Ошибок нет.
pub(super) fn slot<T>(core: &Core, key: &super::deep_book_mem::Key, f: impl FnOnce(&mut Slot) -> T) -> T {
    f(lk(&core.inner.deep_books).slots.entry(key.clone()).or_default())
}

/// Сроки площадки: (снимок и окно запроса — venue.book_stale_ms, окно после сбоя — не короче). Не задана — 0: снимок не живёт
/// (без неё exec_book.rs стакана не даёт). Ошибок нет.
fn windows(core: &Core, v: &VenueId) -> (Duration, Duration) {
    let ms = super::exec_book::setting(core, v, "venue.book_stale_ms").unwrap_or_default();
    let fail = super::exec_book_fail::window(core, v).map_or(0, |x| x.0);
    (Duration::from_millis(ms), Duration::from_millis(ms.max(fail)))
}

/// Что делает: сколько монет площадка возьмёт сейчас — для доступной части (решение 528). Принимает: ядро, площадку, монету ядра,
/// количество, ответ quote_fills адаптера. Возвращает: у биржи при нехватке — глубину лучшего стакана; иначе — тот же ответ.
/// Ошибок нет: стакан не получен — ответ адаптера.
pub(super) async fn fill(core: &Core, v: &VenueId, a: &Asset, qty: Decimal, seen: Decimal) -> Decimal {
    if seen >= qty || super::trade_ops::kind(core, v) != Ok(VenueKind::Cex) {
        return seen;
    }
    let Ok(b) = Box::pin(book(core, v, a, qty)).await else { return seen };
    b.snap.book().map(coins).unwrap_or_default().min(qty).max(seen)
}

/// Наш ордер ушёл — снимок, окно и ответы в пути больше не годятся. Ошибок нет.
pub(super) fn forget(core: &Core, v: &VenueId, a: &Asset) {
    let key = (v.clone(), super::venue_ticker::on_venue(core, a, v).ticker);
    if let Some(s) = lk(&core.inner.deep_books).slots.get_mut(&key) {
        s.forget();
    }
}

/// Что делает: цена порога для лимитной продажи по самому полному стакану (шапка, guard). Принимает: стакан котировки, нижнюю
/// цену части (решение 661), границу продажи (remeasure.rs), рыночный ли ордер. Возвращает: ниже какой цены лимит не ставить;
/// None — стакан обычный, ордер рыночный или нажал человек без порога. Ошибка: порога нет, а продаёт автомат — ордера нет.
pub(super) fn guard(book: Option<&Book>, part: Option<Decimal>, sale: Option<&Remeasure>, market: bool) -> Result<Option<Decimal>, OpError> {
    if market || book.is_none_or(|b| b.snap.asked().is_none()) {
        return Ok(None);
    }
    let limit = part.or(sale.and_then(|r| r.limit));
    if limit.is_none() && !super::risk_count::is_manual() {
        let text = "обычного стакана на всё не хватает, а порога убытка нет — по самому полному стакану бот сам не продаёт, решает человек (решение 751)";
        return Err(OpError::from(text.to_string()));
    }
    Ok(limit)
}
