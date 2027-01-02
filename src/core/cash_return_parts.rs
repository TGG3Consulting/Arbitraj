//! Файл: core/cash_return_parts.rs
//! Что делает: решение 227 — возврат выручки USDT закрытой сделки ПО ЧАСТЯМ: часть = площадка, где лежит выручка
//! продаж сделки (deal.sells по площадкам), сумма части = выручка продаж на этой площадке минус их комиссия в котируемой
//! монете этой площадки; каждая часть — своим переводом на площадку покупки. Живой случай 20261108104958308JCT
//! (bingx → bitget): часть продана на Bitget (≈137.10 USDT), остаток перегнан на DEX (w7) и продан там (≈342.29 USDT);
//! возврат шёл одним перегоном с bsc_dex суммой всей выручки (479.25), повтор забрал все свободные USDT w7 (387.56 —
//! вместе с оборотными деньгами другого направления), 136.96 USDT остались на Bitget, возврат помечен «вернулись».
//! Хранение (совместимо со старыми сделками): Deal.usdt_return — первая часть (площадка, где сделка закрылась, —
//! как до решения 227), Deal.usdt_return_parts — остальные (serde default: у старых сделок пусто). Часть узнаётся по
//! площадке, где лежат USDT, и номеру на ней (Spot; решение 770: на одной бирже бывают выручка в двух валютах и дошедшие куски);
//! в одной валюте на площадке одна часть, номера в записи нет.
//! Ключ части для команд экрана «Ручное управление» и Telegram: первая — id сделки (как раньше), остальные —
//! «<id>@<площадка>» (поле deal_id команд UsdtRetry / UsdtReturnedManually), с номером — «<id>@<площадка>#2».
//! Кто вызывает: cash_return_deal.rs (части при закрытии), cash_return_state.rs (set), cash_return_state/restart.rs,
//! cash_return_retry.rs / cash_return_attempt.rs (часть повтора), manual_cash.rs, manual_feed.rs, тесты.
//! От чего зависит: deal.rs, cash_return_state.rs (UsdtReturn).
//! Настройки: нет (котируемая монета площадки и допуск usdt.return_tolerance_usd — у вызывающего).

use rust_decimal::Decimal;

use crate::core::types::VenueId;

use super::cash_return_state::UsdtReturn;
use super::deal::Deal;

/// Место части возврата (решение 770): площадка-отправитель и номер части на ней. None — первая: у сделки в одной валюте других не бывает.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Spot {
    pub at: VenueId,
    pub no: Option<u32>,
}

impl From<&VenueId> for Spot {
    /// Первая часть площадки.
    fn from(at: &VenueId) -> Self {
        Self { at: at.clone(), no: None }
    }
}

impl From<&Spot> for Spot {
    fn from(x: &Spot) -> Self {
        x.clone()
    }
}

/// Все части возврата сделки: первая (Deal.usdt_return), затем остальные. Ошибок нет.
pub fn all(d: &Deal) -> Vec<&UsdtReturn> {
    d.usdt_return
        .iter()
        .chain(d.usdt_return_parts.iter())
        .collect()
}

/// Возврат сделки закончен — ВСЕ части вернулись или перегнаны вручную (решение 227). Частей нет — false. Ошибок нет.
pub fn all_done(d: &Deal) -> bool {
    let v = all(d);
    !v.is_empty() && v.iter().all(|p| p.finished())
}

/// Часть площадки: первая, а если её нет — с наименьшим номером. Принимает: сделку, площадку (None — первая часть сделки). Ошибок нет.
pub fn get<'a>(d: &'a Deal, at: Option<&VenueId>) -> Option<&'a UsdtReturn> {
    match at {
        None => d.usdt_return.as_ref(),
        Some(v) => all(d).into_iter().filter(|p| p.venue() == v).min_by_key(|p| p.spot().no),
    }
}

/// Часть ровно на этом месте (решение 770). Ошибок нет.
pub fn part<'a>(d: &'a Deal, spot: &Spot) -> Option<&'a UsdtReturn> {
    all(d).into_iter().find(|p| p.spot() == *spot)
}

/// Часть по разобранному ключу команды (parse): места нет — первая часть сделки. Ошибок нет.
pub fn by_key<'a>(d: &'a Deal, spot: Option<&Spot>) -> Option<&'a UsdtReturn> {
    spot.map_or(d.usdt_return.as_ref(), |x| part(d, x))
}

/// Ставит состояние части (по её месту: площадка и номер): заменяет часть на том же месте, иначе — первой (если её нет) или
/// новой остальной. Решение 770: валюта части переходит в новое состояние, если оно её не называет — сбой, захват, кусок и
/// «Перегнать» подпись не теряют. Принимает: сделку, состояние. Ошибок нет.
pub fn put(d: &mut Deal, mut state: UsdtReturn) {
    let spot = state.spot();
    if state.cur().is_none()
        && let Some(had) = part(d, &spot).and_then(UsdtReturn::cur).map(str::to_string)
    {
        state.sign(had);
    }
    // Решение 611: «перевод мог уйти» переживает новую неудачу, снимается с окончанием части.
    super::cash_return_state::doubt::track(d, &mut state);
    // Решение 770: часть вернулась — её обмены и их затраты переходят в неё.
    super::deal_return_cost::fold(d, &mut state);
    // Переход части в ручной разбор. Позднейшие комиссии других частей изменят итог сделки.
    if let UsdtReturn::NotReturned {
        result_at_failure,
        ..
    } = &mut state
    {
        *result_at_failure = d.result_usd.map(|result| {
            // При составном возврате уже дошедшие куски могут ждать применения к result_usd.
            let old_cost = part(d, &spot).and_then(|p| super::deal_return_cost::value(d, p));
            let known = super::deal_return_cost::known(d) - old_cost.unwrap_or_default();
            result - (known - d.return_cost_usd.unwrap_or_default())
        });
    }
    match &d.usdt_return {
        None => d.usdt_return = Some(state),
        Some(p) if p.spot() == spot => d.usdt_return = Some(state),
        Some(_) => match d.usdt_return_parts.iter_mut().find(|p| p.spot() == spot) {
            Some(x) => *x = state,
            None => d.usdt_return_parts.push(state),
        },
    }
}

/// Подписывает часть валютой выручки, если подписи нет (решение 770). Принимает: сделку, место части, тикер (None — неясна:
/// ничего). Ошибок нет.
pub(super) fn sign(d: &mut Deal, spot: impl Into<Spot>, cur: Option<String>) {
    let spot = spot.into();
    let part = d.usdt_return.iter_mut().chain(d.usdt_return_parts.iter_mut()).find(|p| p.spot() == spot);
    if let (Some(p), Some(cur)) = (part.filter(|p| p.cur().is_none()), cur) {
        p.sign(cur);
    }
}

/// Правит часть на этом месте. Принимает: сделку, место, правку. Возвращает: что вернула правка; None — части нет. Ошибок нет.
pub(super) fn edit<T>(d: &mut Deal, spot: &Spot, f: impl FnOnce(&mut UsdtReturn) -> T) -> Option<T> {
    d.usdt_return.iter_mut().chain(d.usdt_return_parts.iter_mut()).find(|p| p.spot() == *spot).map(f)
}

/// Ключ части для команд (решение 227): первая часть сделки — id сделки, остальные — «<id>@<площадка>»; решение 770: вторая и дальше
/// на той же площадке — «<id>@<площадка>#<номер>». Ошибок нет.
pub fn key(d: &Deal, spot: impl Into<Spot>) -> String {
    let spot = spot.into();
    match (&d.usdt_return, spot.no) {
        (Some(p), _) if p.spot() == spot => d.id.clone(),
        (_, None) => format!("{}@{}", d.id, spot.at.0),
        (_, Some(n)) => format!("{}@{}#{n}", d.id, spot.at.0),
    }
}

/// Разбор ключа части: (id сделки, место; None — первая часть). Ошибок нет.
pub fn parse(key: &str) -> (&str, Option<Spot>) {
    let Some((id, v)) = key.rsplit_once('@').filter(|(id, v)| !id.is_empty() && !v.is_empty()) else {
        return (key, None);
    };
    let numbered = v.rsplit_once('#').and_then(|(v, n)| Some((v, n.parse::<u32>().ok()?))).filter(|(v, _)| !v.is_empty());
    let (v, no) = numbered.map_or((v, None), |(v, n)| (v, Some(n)));
    (id, Some(Spot { at: VenueId(v.to_string()), no }))
}

/// Выручка продаж БОТА на площадке до комиссии (Σ исполнено × средняя); ввода «Продано вручную» здесь нет. Принимает: сделку, площадку. Ошибок нет.
pub fn sold_at(d: &Deal, at: &VenueId) -> Decimal {
    d.sells
        .iter()
        .filter(|r| r.request.venue == *at)
        .map(|r| r.filled_qty * r.avg_price)
        .sum()
}

/// Выручка сделки на одной площадке в одной валюте, за вычетом комиссий, взятых ею (решение 770).
#[derive(Debug, Clone, PartialEq)]
pub struct Money {
    pub at: VenueId,
    pub cur: String,
    pub amount: Decimal,
}

/// Решение 770: где и в какой валюте лежит выручка сделки — по её снимку валют: учёт выручки (Deal.cash_parts — с ней и та, что перешла от прежней сделки кнопкой «Вернуть
/// боту») и продажи до появления снимка, которых в учёте нет. Комиссия вычитается из той валюты, которой взята. Порядок: площадка закрытия первой, на площадке —
/// основная валюта первой. None — снимка нет (валюта одна) или площадки в нём нет: сумма считается как раньше. Ошибок нет.
pub fn money(d: &Deal) -> Option<Vec<Money>> {
    use crate::core::types::Cash;
    let cash = d.cash.as_ref()?;
    let mut sold: Vec<Money> = vec![];
    let mut add = |at: &VenueId, cur: &str, amount: Decimal| match sold.iter_mut().find(|m| m.at == *at && m.cur == cur) {
        Some(m) => m.amount += amount,
        None => sold.push(Money { at: at.clone(), cur: cur.to_string(), amount }),
    };
    for r in &d.sells {
        add(&r.request.venue, cash.name(&r.request.venue, &r.request.cash).ok()?, r.filled_qty * r.avg_price);
    }
    // Ввод «Продано вручную» — в названной валюте; не названа — в основной валюте площадки.
    for h in d.human_sales.iter().filter(|h| h.amount > Decimal::ZERO) {
        add(&h.venue, h.cur.as_deref().map_or_else(|| cash.name(&h.venue, &Cash::Base).ok(), Some)?, h.amount);
    }
    for p in &d.cash_parts {
        match sold.iter_mut().find(|m| m.at == p.venue && m.cur == p.quote) {
            // В учёте больше — перешло от прежней сделки; меньше — часть продаж была до снимка.
            Some(m) => m.amount = m.amount.max(p.raw + p.gone),
            None => sold.push(Money { at: p.venue.clone(), cur: p.quote.clone(), amount: p.raw + p.gone }),
        }
    }
    for m in &mut sold {
        let all = m.amount;
        m.amount -= d.sells.iter().filter(|r| r.request.venue == m.at).map(|r| r.fee_in(&m.cur)).sum::<Decimal>();
        // Ушло другой сделке («Вернуть боту») — со своей долей комиссии.
        let gone: Decimal = d.cash_parts.iter().filter(|p| p.venue == m.at && p.quote == m.cur).map(|p| p.gone).sum();
        m.amount -= (m.amount * gone).checked_div(all).unwrap_or_default();
    }
    sold.retain(|m| m.amount > Decimal::ZERO);
    let main = |m: &Money| cash.name(&m.at, &Cash::Base).is_ok_and(|c| c == m.cur);
    sold.sort_by_key(|m| (m.at != d.at, !main(m)));
    Some(sold)
}

/// Сумма части: выручка продаж на площадке минус их комиссия в котируемой монете этой площадки (решение 118: уходит
/// то, что пришло). Принимает: сделку, площадку, тикер котируемой (None — не задан: без вычета). Может быть ≤ 0.
/// Ошибок нет.
/// Решение 770: у сделки со снимком валют — только деньги в валюте `quote`: разные валюты одной суммой не бывают.
pub fn amount_at(d: &Deal, at: &VenueId, quote: Option<&str>) -> Decimal {
    if let (Some(all), Some(q)) = (money(d), quote) {
        return all.into_iter().filter(|m| m.at == *at && m.cur == q).map(|m| m.amount).sum();
    }
    let fee: Decimal = match quote {
        Some(q) => d
            .sells
            .iter()
            .filter(|r| r.request.venue == *at)
            .map(|r| r.fee_in(q))
            .sum(),
        None => Decimal::ZERO,
    };
    sold_at(d, at) - fee + super::manual_own::human_sale::sum_at(d, at)
}

/// Площадки выручки продаж в порядке первой продажи (без повторов), затем площадка ввода человека (решение 587).
pub fn sell_venues(d: &Deal) -> Vec<VenueId> {
    let mut v: Vec<VenueId> = Vec::new();
    let bot = d.sells.iter().map(|r| &r.request.venue);
    for x in bot.chain(super::manual_own::human_sale::venues(d)) {
        if !v.contains(x) {
            v.push(x.clone());
        }
    }
    v
}

/// Части возврата по продажам (решение 227): каждая площадка выручки, кроме площадки покупки (там USDT уже дома), с
/// суммой amount_at > 0. Первой идёт площадка, где сделка закрылась (deal.at), если у неё есть часть.
/// Принимает: сделку, котируемую монету площадки (функция: площадка → тикер; None — не задана).
/// Возвращает: [(площадка, сумма)]. Ошибок нет.
pub fn split(d: &Deal, quote: impl Fn(&VenueId) -> Option<String>) -> Vec<(VenueId, Decimal)> {
    let mut out: Vec<(VenueId, Decimal)> = sell_venues(d)
        .into_iter()
        .filter(|v| *v != d.direction.buy_on)
        .map(|v| {
            let a = amount_at(d, &v, quote(&v).as_deref());
            (v, a)
        })
        .filter(|(_, a)| *a > Decimal::ZERO)
        .collect();
    if let Some(i) = out.iter().position(|(v, _)| *v == d.at) {
        let first = out.remove(i);
        out.insert(0, first);
    }
    out
}

/// Продавала ли сделка не только на площадке закрытия (deal.at) — тогда возврат по частям. Ошибок нет.
pub fn multi(d: &Deal) -> bool {
    d.sells.iter().any(|r| r.request.venue != d.at)
}

/// Сумма попытки возврата части (решение 227): ровно сумма части, не свободный баланс площадки. Допуск (решение 227,
/// допуск; Тигран 08.11 «по копейкам — если это меньше одного USDT, то ок»): биржа зачислила на копейки меньше расчёта
/// — свободно меньше части, но не меньше (часть − допуск) → отправляется свободный остаток; допуск только уменьшает
/// сумму, никогда не увеличивает. Принимает: свободно на площадке, сумму части, допуск (None — не задан: строго).
/// Возвращает: сумму к отправке (≤ части). Ошибки: сумма части ≤ 0; свободно меньше части сверх допуска или
/// свободно 0 (чужие USDT не трогаем — ждать или «не вернулись» по решению 163).
pub fn send_amount(free: Decimal, part: Decimal, tol: Option<Decimal>) -> Result<Decimal, String> {
    if part <= Decimal::ZERO {
        return Err(format!("сумма части {part} — нечего возвращать"));
    }
    if free >= part {
        return Ok(part);
    }
    match tol {
        Some(t) if free > Decimal::ZERO && free >= part - t => Ok(free),
        _ => Err(format!(
            "свободно {free}, меньше суммы части {part} — чужие USDT не трогаем, ждём"
        )),
    }
}
