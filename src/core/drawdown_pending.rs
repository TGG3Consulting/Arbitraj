//! Файл: core/drawdown_pending.rs
//! Что делает: решение 414 — плановые затраты возврата USDT в теоретическом балансе направления (вынесено из
//! drawdown_ledger.rs) и «не вернулось» у сделки. У закрытой сделки пары с незаконченным возвратом — затраты стадии
//! «возврат USDT» плана (costs_types.rs RETURN_STAGE, в USDT) на долю незаконченного; после «вернулись» факт уже в
//! итоге сделки (решение 236).
//! Ревью t199, С1: в ledger::finish итог дня (daily::settle → commit) идёт ДО решения о возврате и сохранения сделки —
//! в учёте ядра она ещё без частей возврата. Поэтому сделка, ради которой пересчитывается итог дня, передаёт свою
//! плановую стоимость возврата сама (Book.cur → Cur, ставят daily.rs settle и record): закрывается — то, что будет
//! после подготовки возврата в ledger::finish (решение 236; возврат нужен, выручка не на площадке покупки — весь
//! план; нет — 0); поправка закрытой (копия с частями) — по её частям. Остальные сделки — по учёту ядра (набор unsettled.rs).
//! «Не вернулось» (ревью t199, мелкое 2): «не вернулись» с принятым площадкой выводом (cash_accepted.rs) — деньги со
//! счёта-отправителя ушли (а дошли ли — после перезапуска не видно; по BSC перевод идёт секунды-минуты) — принятое
//! вычитается; у «идёт» — нет: деньги в пути и на счёте покупки их ещё нет, а зачисление сразу делает часть
//! «вернулись». Куски общего возврата группы: дошедший кусок уменьшает сумму части до остатка (cash_return_pieces.rs)
//! — двойного счёта нет.
//! Повторное ревью: «как решит prepare» — только в самом закрытии (daily::settle_close из ledger::finish) и не у сделки
//! в чужом общем возврате группы (shared_in); Cur закрываемой сделки держится в Inner.draw_closing до её сохранения —
//! пересчёт итога дня из-за другой сделки в этом окне видит её затраты.
//! Решение 770: части возврата и ожидание группы — в своих валютах; здесь они складываются в валюте сети, по K входа сделки.
//! Кто вызывает: drawdown_ledger.rs (count, own_of), daily_commit.rs (pending), daily.rs (cur, closing), ledger.rs
//! (Closing — охрана отметки закрываемой сделки, снимает в Drop).
//! От чего зависит: cash_return_parts.rs, cash_accepted.rs (sent_of), cash_return_deal.rs (wanted, multi),
//! uncapped_replay_plan.rs (PlanLine), day_pair.rs, unsettled.rs, drawdown_ledger.rs (pair_fn).
//! Настройки: нет (usdt_return.mode — через cash_return_deal::wanted).

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;

use super::cash_return_state::{Label, UsdtReturn};
use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use crate::core::types::VenueId;

/// Сделка, ради которой пересчитывается итог дня: её пара и плановые затраты возврата (С1).
#[derive(Debug, Clone, PartialEq)]
pub struct Cur {
    pub id: String,
    pub pair: String,
    pub cost: Decimal,
}

/// Сумма валюты `cur` на площадке — в валюте сети, по K входа сделки (решение 770). У сделки без снимка валют — как есть. K нет — 0: такая сумма
/// ни прибыли, ни убытка не рисует, а 1:1 нарисовала бы. Ошибок нет.
fn in_net(d: &Deal, venue: &VenueId, cur: Option<&str>, sum: Decimal) -> Decimal {
    super::deal_cash::value_in(d, venue, cur, sum).unwrap_or_default()
}

/// Вся часть в валюте сети: перевод — в её валюте, обмен — в отдаваемой, там, где деньги лежат. Ошибок нет.
fn whole(d: &Deal, p: &UsdtReturn) -> Decimal {
    match p.label() {
        Label::Swaps { give, at, .. } => in_net(d, at, Some(give), p.amount()),
        Label::Going { .. } | Label::Waits { .. } | Label::Lost { .. } | Label::Back { .. } | Label::ByHand { .. } => {
            in_net(d, p.venue(), p.cur(), p.amount())
        }
    }
}

/// Выручка, ждущая общего возврата группы, в валюте сети. Ошибок нет.
fn wait(d: &Deal) -> Decimal {
    d.group
        .as_ref()
        .and_then(|g| Some((g.wait.as_ref()?, g.cur.as_deref())))
        .map_or(Decimal::ZERO, |((at, a), cur)| in_net(d, at, cur, *a))
}

/// Что делает: не вернулось — ждущая общего возврата выручка + незаконченные части («не вернулись» — без принятых
/// площадкой выводов, см. шапку), в валюте сети. Решение 770: обмен на площадке покупки (после прихода или на месте) — не здесь: его деньги уже
/// дома и есть в факте. Принимает: сделку. Ошибок нет.
pub fn unreturned(d: &Deal) -> Decimal {
    left(d, false)
}

/// Сколько возврата не закончено, в валюте сети. `home` — считать и обмен, чьи деньги уже на площадке покупки: они дома, но затраты ещё впереди. Ошибок нет.
fn left(d: &Deal, home: bool) -> Decimal {
    let mut sum = wait(d);
    for p in super::cash_return_parts::all(d) {
        sum += match p.label() {
            Label::Back { .. } | Label::ByHand { .. } => Decimal::ZERO,
            Label::Lost { amount, at, .. } => {
                let (sent, _) = super::cash_accepted::sent_of(d, p);
                in_net(d, at, p.cur(), (amount - sent).max(Decimal::ZERO))
            }
            Label::Swaps { at, .. } if !home && *at == d.direction.buy_on => Decimal::ZERO,
            // Обмен: неотданное и уже полученное — по своим K; ожидаемое от ордера не считается дважды.
            Label::Swaps { left, give, got, take, at, .. } => in_net(d, at, Some(give), left) + in_net(d, at, Some(take), got),
            Label::Going { .. } | Label::Waits { .. } => whole(d, p),
        };
    }
    sum
}

/// Строки затрат плана (только нужное — costs_types.rs CostLine в JSON).
#[derive(Deserialize)]
struct PlanReturn {
    #[serde(default)]
    costs: Vec<super::uncapped_replay_plan::PlanLine>,
}

/// Затраты стадии «возврат USDT» плана сделки в USDT (план не читается — 0). Ошибок нет.
pub fn plan_return(d: &Deal) -> Decimal {
    let Ok(p) = PlanReturn::deserialize(&d.plan) else {
        return Decimal::ZERO;
    };
    p.costs
        .iter()
        .filter(|l| l.stage == super::costs_types::RETURN_STAGE)
        .filter_map(|l| l.usdt)
        .sum()
}

/// Что делает: плановые затраты возврата закрытой сделки на долю незаконченного возврата (по её частям).
/// Принимает: сделку. Ошибок нет.
pub fn pending_cost(d: &Deal) -> Decimal {
    if !matches!(d.step, Step::Closed | Step::TakenOver) {
        return Decimal::ZERO;
    }
    let left = left(d, true);
    let total = wait(d)
        + super::cash_return_parts::all(d)
            .into_iter()
            .map(|p| whole(d, p))
            .sum::<Decimal>();
    if left <= Decimal::ZERO || total <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    plan_return(d) * (left / total).min(Decimal::ONE)
}

/// Что делает: С1 — плановые затраты возврата сделки, ради которой пересчитывается итог дня. Само закрытие
/// (`closing`, ledger::finish) и частей возврата ещё нет, сделка не в чужом общем возврате — как решит
/// подготовка возврата в ledger::finish (решение 236): возврат нужен (usdt_return.mode = per_trade или «Продать и перегнать») и выручка не
/// только на площадке покупки — весь план; иначе — по частям (pending_cost).
/// Принимает: ядро, сделку, само ли это закрытие. Возвращает: Cur. Ошибок нет.
pub fn cur(core: &Core, d: &Deal, closing: bool) -> Cur {
    // Повторное ревью, С1′: «как решит prepare» — только в самом закрытии (ledger::finish); поправка закрытой
    // сделки (deal_book::settle_closed — газ, затраты возврата) — по её частям; сделка группы, чья выручка в общем
    // возврате другой сделки (shared_in), своего возврата не имеет.
    let fresh = closing
        && d.step == Step::Closed
        && super::cash_return_parts::all(d).is_empty()
        && wait(d).is_zero()
        && d.group.as_ref().is_none_or(|g| g.shared_in.is_none());
    let cost = if fresh {
        let away = d.at != d.direction.buy_on || super::cash_return_parts::multi(d);
        if away && super::cash_return_deal::wanted(core, d) && d.proceeds > Decimal::ZERO {
            plan_return(d)
        } else {
            Decimal::ZERO
        }
    } else {
        pending_cost(d)
    };
    Cur {
        id: d.id.clone(),
        pair: super::day_pair::of_direction(core, &d.direction),
        cost,
    }
}

/// Что делает: плановые затраты возврата по всем парам (один проход по набору unsettled); сделка `cur` — по своему
/// значению вместо записи учёта ядра. Принимает: ядро, текущую сделку пересчёта. Возвращает: id пары → сумма (только
/// ненулевые). Ошибок нет. Замки: deals (коротко).
pub fn pending(core: &Core, cur: Option<&Cur>) -> BTreeMap<String, Decimal> {
    let pair = super::drawdown_ledger::pair_fn(core);
    let ids = super::unsettled::ids(core);
    // Остаток С1: закрываемые сейчас сделки (между итогом дня и сохранением в ledger::finish) — по их Cur в любом
    // пересчёте; сделка этого пересчёта — по своему.
    let mut over: BTreeMap<String, Cur> = lk(&core.inner.draw_closing).clone();
    if let Some(c) = cur {
        over.insert(c.id.clone(), c.clone());
    }
    let mut out: BTreeMap<String, Decimal> = BTreeMap::new();
    {
        let deals = lk(&core.inner.deals);
        for d in ids.iter().filter_map(|id| deals.get(id)) {
            if over.contains_key(&d.id) {
                continue;
            }
            let c = pending_cost(d);
            if !c.is_zero() {
                *out.entry(pair(d)).or_default() += c;
            }
        }
    }
    for c in over.values().filter(|c| !c.cost.is_zero()) {
        *out.entry(c.pair.clone()).or_default() += c.cost;
    }
    out
}

/// Отметка закрываемой сделки в Inner.draw_closing: снимается в Drop (финальное ревью t199 — и при панике в подготовке
/// возврата или сохранении). Ставит ledger::finish до итога дня, снимает — после сохранения (drop).
pub struct Closing {
    core: Core,
    id: String,
}

impl Closing {
    /// Что делает: охрана отметки сделки (саму отметку ставит daily::settle_close). Принимает: ядро, ID. Ошибок нет.
    pub fn new(core: &Core, id: &str) -> Closing {
        Closing {
            core: core.clone(),
            id: id.to_string(),
        }
    }
}

impl Drop for Closing {
    /// Снимает отметку закрываемой сделки. Ошибок нет.
    fn drop(&mut self) {
        closing(&self.core, &self.id, None);
    }
}

/// Что делает: остаток С1 — закрываемая сделка (ledger::finish) держит свои плановые затраты в Inner.draw_closing от
/// итога дня до сохранения (`Some` — поставить, `None` — снять после сохранения). Принимает: ядро, ID, Cur. Ошибок
/// нет. Замок: draw_closing (коротко).
pub fn closing(core: &Core, id: &str, c: Option<Cur>) {
    let mut m = lk(&core.inner.draw_closing);
    match c {
        Some(c) => {
            m.insert(id.to_string(), c);
        }
        None => {
            m.remove(id);
        }
    }
}
