//! Файл: core/manual_own/human_hold.rs
//! Что делает: решение 587 (п. 4) — перевод части с вводом человека начинается и повторяется, только пока бот видит на счёте
//! всю сумму. Бот не знает, чьи USDT лежат на площадке: повтор по расписанию мог бы забрать деньги, пришедшие позже.
//! - проверка баланса перед отправкой обязательна (cash_relay_retry.rs), даже если ожидание не настроено;
//! - сумма видна — seen = да, hold = да (в резерве вся сумма, покупки её не берут);
//! - не видна или баланс не прочитан — попытка кончается, hold = нет, автоматических повторов нет («не вернулись», кнопка);
//! - площадка отказала в выводе, а деньги были видны — повторы идут, как у обычной сделки;
//! - «Перегнать» по неподтверждённому вводу не удалась и вывод не ушёл — hold снова нет.
//!
//! Допуск usdt.return_tolerance_usd у части с вводом действует и на первой попытке: ввод на цент больше факта не требует кнопки.
//! Сделок без ввода человека модуль не касается: каждая функция сразу возвращает прежнее.
//! Кто вызывает: cash_relay_retry.rs (slack, enough, seen), cash_return_attempt.rs и cash_return_pieces.rs (watched),
//! cash_return_retry.rs
//! (no_retry), cash_return.rs (sent).
//! От чего зависит: human_sale.rs, cash_return_attempt.rs (tolerance), cash_return_parts.rs, cash_accepted.rs, engine.rs.
//! Настройки: usdt.return_tolerance_usd (через cash_return_attempt::tolerance).

use rust_decimal::Decimal;

use crate::core::cash_return_parts::{Spot, part};
use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::op_error::OpError;
use crate::core::types::VenueId;

use super::human_sale::{holder, main_of, sum_at};

/// Есть ли в деньгах этой части ввод человека (больше 0). Принимает: ядро, id сделки (None — перегон вне сделки),
/// место части. Ошибок нет.
pub fn at(core: &Core, deal: Option<&str>, spot: impl Into<Spot>) -> bool {
    let spot = spot.into();
    let main = main_of(core, &spot.at);
    let deals = lk(&core.inner.deals);
    let d = deal.and_then(|id| deals.get(id));
    d.is_some_and(|d| holder(d, &spot, &main) && sum_at(d, &spot.at) > Decimal::ZERO)
}

/// Ставит отметки ввода площадки: seen и, если задано, hold. Принимает: сделку, площадку, отметки. Ошибок нет.
pub fn mark(d: &mut Deal, v: &VenueId, seen: bool, hold: Option<bool>) {
    for h in d.human_sales.iter_mut().filter(|h| h.venue == *v) {
        h.seen = seen;
        h.hold = hold.unwrap_or(h.hold);
    }
}

/// Отметки ввода в учёте под его замком (в базу — ближайшей записью сделки). Ошибок нет: сделки нет или ввод не в этой части (решение 770) — ничего.
fn put(core: &Core, deal: &str, spot: &Spot, seen: bool, hold: Option<bool>) {
    let main = main_of(core, &spot.at);
    if let Some(d) = lk(&core.inner.deals).get_mut(deal)
        && holder(d, spot, &main)
    {
        mark(d, &spot.at, seen, hold);
    }
}

/// Допуск нехватки первой попытки части с вводом: сумма перегона — вся часть (у повтора с уменьшенной суммой допуск уже
/// взят). Принимает: ядро, сделку, место части, сумму перегона. Возвращает: допуск (0 — строго). Ошибок нет.
pub fn slack(core: &Core, deal: Option<&str>, spot: impl Into<Spot>, amount: Decimal) -> Decimal {
    let spot = spot.into();
    let main = main_of(core, &spot.at);
    let whole = {
        let deals = lk(&core.inner.deals);
        deal.and_then(|id| deals.get(id)).is_some_and(|d| {
            let going = part(d, &spot).is_some_and(|p| p.moving().is_some() && p.amount() == amount);
            going && holder(d, &spot, &main) && sum_at(d, &spot.at) > Decimal::ZERO
        })
    };
    let tol = whole.then(|| crate::core::cash_return_attempt::tolerance(core, &spot.at));
    tol.flatten().unwrap_or_default()
}

/// Хватает ли денег: доступно (свободно − резерв других) не меньше нужного; с допуском — меньше не больше чем на него и
/// больше 0. Принимает: доступно, нужно, допуск. Ошибок нет.
pub fn enough(have: Decimal, need: Decimal, slack: Decimal) -> bool {
    have >= need || (slack > Decimal::ZERO && have > Decimal::ZERO && have >= need - slack)
}

/// Итог проверки баланса части с вводом: видна — seen и hold; не видна — ни того, ни другого. Ушло меньше суммы (допуск)
/// — строка в хронологию. Принимает: ядро, сделку, площадку, сумму перегона, итог проверки. Возвращает: его же.
pub async fn seen(
    core: &Core,
    deal: Option<&str>,
    spot: impl Into<Spot>,
    amount: Decimal,
    r: Result<Decimal, OpError>,
) -> Result<Decimal, OpError> {
    let spot = spot.into();
    let Some(id) = deal.filter(|_| at(core, deal, &spot)) else {
        return r;
    };
    put(core, id, &spot, r.is_ok(), Some(r.is_ok()));
    if let Ok(got) = &r
        && *got < amount
    {
        let cur = lk(&core.inner.deals).get(id).and_then(|d| part(d, &spot)?.cur().map(str::to_string));
        let t = format!(
            "отправляется {got} вместо {amount}: на площадке меньше на {} {} — в пределах допуска usdt.return_tolerance_usd",
            amount - got,
            cur.unwrap_or_else(|| crate::core::quote_unit::of(core, &spot.at))
        );
        note(core, id, &t).await;
    }
    r
}

/// Строка в хронологию закрытой сделки. Её часть возврата в это время пишет перегон («вывод принят», «вернулись»), поэтому
/// правка — под замком учёта, а в базу идёт текущая запись (cash_accepted.rs persist), не копия: ledger::save с копией стёр бы
/// отметку перегона, и «Перегнать» отправил бы деньги второй раз. Принимает: ядро, сделку, текст. Ошибок нет.
pub async fn note(core: &Core, deal: &str, text: &str) {
    if let Some(d) = lk(&core.inner.deals).get_mut(deal) {
        d.note(text);
    }
    crate::core::cash_accepted::persist(core, deal).await;
}

/// Начало попытки «Перегнать» или повтора: отметка seen снята, сделка записана в базу (И5: без записи денег не двигаем).
/// Принимает: ядро, сделку, место части. Возвращает: был ли ввод подтверждён до попытки. Ошибки: база.
pub async fn begin(core: &Core, deal: &str, spot: impl Into<Spot>) -> Result<bool, OpError> {
    let spot = spot.into();
    let held = {
        let deals = lk(&core.inner.deals);
        deals.get(deal).is_none_or(|d| super::human_sale::unproven(d, &spot.at).is_zero())
    };
    put(core, deal, &spot, false, None);
    super::human_sale::confirm(core, deal).await?;
    Ok(held)
}

/// Один перевод денег сделки под этими правилами: begin, сам перевод, при ошибке — end. Общий для попытки части
/// (cash_return_attempt.rs) и кусков возврата группы (cash_return_pieces.rs). Принимает: ядро, сделку, площадку, перевод
/// (в куче, Box::pin — путь чувствителен к стеку, решение 389). Возвращает: его итог. Ошибки: база не приняла запись (перевод не начат), ошибка перевода.
pub async fn watched<T>(
    core: &Core,
    deal: &str,
    spot: impl Into<Spot>,
    job: impl Future<Output = Result<T, OpError>>,
) -> Result<T, OpError> {
    let spot = spot.into();
    let held = Box::pin(begin(core, deal, &spot)).await?;
    let r = job.await;
    if let Err(e) = &r {
        end(core, deal, &spot, held, e);
    }
    r
}

/// Конец попытки с ошибкой: денег не было видно, либо вывод точно не ушёл, а ввод до попытки не был подтверждён, — hold
/// снова нет. Принимает: ядро, сделку, место части, был ли подтверждён (begin), ошибку. Ошибок нет: ввод не в этой части (решение 770) — ничего.
pub fn end(core: &Core, deal: &str, spot: impl Into<Spot>, held: bool, e: &OpError) {
    let spot = spot.into();
    let main = main_of(core, &spot.at);
    if let Some(d) = lk(&core.inner.deals).get_mut(deal)
        && holder(d, &spot, &main)
    {
        let seen = d.human_sales.iter().any(|h| h.venue == spot.at && h.seen);
        if !seen || (!held && e.withdraw_unsent()) {
            mark(d, &spot.at, seen, Some(false));
        }
    }
}

/// Можно ли повторять сбой попытки самим: у части с вводом — только если вся сумма была видна на счёте. Нельзя — hold
/// снимается. Принимает: ядро, сделку, место части. Возвращает: текст отказа или None (повтор по настройкам). Ошибок нет.
pub fn no_retry(core: &Core, deal: &str, spot: &Spot) -> Option<&'static str> {
    let (v, main) = (&spot.at, main_of(core, &spot.at));
    let mut deals = lk(&core.inner.deals);
    let d = deals.get_mut(deal)?;
    if !holder(d, spot, &main) || sum_at(d, v) <= Decimal::ZERO || d.human_sales.iter().any(|h| h.venue == *v && h.seen) {
        return None;
    }
    mark(d, v, false, Some(false));
    Some("вся сумма (выручка бота и ваш ввод) на счёте не видна или не проверена — сам бот не повторяет, чтобы не взять чужие деньги")
}

/// Сколько на деле ушло с площадки перегоном части с вводом — по принятому площадкой выводу (cash_accepted.rs), а не по
/// запрошенной сумме: при допуске уходит меньше, разница — не затрата (решение 236). Принимает: сделку, ID перегона,
/// площадку. Возвращает: None — ввода нет или запись вывода не нашлась. Ошибок нет.
pub fn sent_fact(d: &Deal, relay: &str, v: &VenueId) -> Option<Decimal> {
    if sum_at(d, v) <= Decimal::ZERO {
        return None;
    }
    let out = d.usdt_accepted.iter().find(|a| a.relay == relay && a.from == *v);
    out.map(|a| a.qty)
}

/// Как sent_fact — по ID перегона из учёта; нет факта — `planned`. Принимает: ядро, ID перегона, площадку, расчётную сумму.
pub fn sent(core: &Core, relay: &str, v: &VenueId, planned: Decimal) -> Decimal {
    let (own, main) = (crate::core::cash_return_hold::owner_of(core, relay), main_of(core, v));
    let deals = lk(&core.inner.deals);
    let d = own.and_then(|id| deals.get(&id)).filter(|d| holder(d, &crate::core::relay_owner::spot(&d.id, relay, v), &main));
    d.and_then(|d| sent_fact(d, relay, v)).unwrap_or(planned)
}
