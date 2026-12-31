//! Файл: core/deal_return_cost.rs
//! Что делает: решение 236 (Тигран 08–09.11: «везде, всегда — точная, честная сумма с учётом ВСЕХ затрат, и в плане, и в
//! фиксации прибыли/убытка») — затраты возврата выручки USDT на площадку покупки входят в итог сделки (result_usd).
//! Было (факт кода): итог = выручка − вложено − затраты (ledger::finish), возврат шёл после закрытия, его затраты
//! (комиссия вывода USDT, газ кошелька DEX) в итог не входили; план их считал (costs.rs, строки «возврат USDT»).
//! Затраты части «вернулись» = ушло с площадки после округления до точности вывода (sent) − зачислено + затраты вывода
//! не в USDT в USDT (газ BNB кошелька — fee_usd). Комиссия вывода в USDT уже в разнице sent − credited (так же, как
//! комиссия вывода монеты — в «отправлено − дошло», fills::transfer; на данных бота разница = комиссии справочника).
//! Остаток округления (amount − sent) лежит на площадке-отправителе — деньги не потеряны, не затрата.
//! Запись до решения 236 (sent нет): затраты = amount − credited (другого факта в записи нет; включает остаток
//! округления, газа нет). «Не вернулись» — затрат возврата нет: в итог не входят. «Перегнано вручную» (решение 236,
//! дополнение п. 2, техлид 09.11): человек отвечает, сколько зачислено, — затраты = сумма части − зачислено, как у
//! «вернулись»; не ответил («-») — неизвестны, в итог не входят (пометка).
//! Итог меняется, когда часть становится «вернулись» (cash_return_state::set): итог дня (daily::settle с −разницей),
//! статистика монеты (gas_stats), журнал core.usdt_return; старые записи — при загрузке, в памяти (ledger_load.rs).
//! Кто вызывает: cash_return_state.rs (set), ledger.rs (finish), ledger_load.rs, cash_return.rs (relay_try — Relayed),
//! deal_text.rs, manual_outcome.rs, cash_return_pieces.rs (куски общего возврата группы, решение 394).
//! От чего зависит: deal.rs, cash_return_state.rs, cash_return_parts.rs, daily.rs, daily_commit.rs, gas_stats.rs,
//! fills.rs (перевод затраты в USDT), deps.rs (журнал), deal_book.rs (начисление поправки в учёт сделки, решение 257).
//! Настройки: нет (котируемая монета площадки venue.quote_asset — у вызывающего).

use rust_decimal::Decimal;

use crate::core::types::{Cost, VenueId};
use crate::storage::journal::Level;

use super::cash_return_parts::Spot;
use super::cash_return_state::{SwapDone, UsdtReturn};
use super::deal::Deal;
use super::deal_cash::ReturnStep;
use super::deal_group::PiecesDone;
use super::engine::Core;

pub mod past;

/// Итог одного перегона USDT (cash_return::relay_try).
#[derive(Debug, Clone, PartialEq)]
pub struct Relayed {
    /// Ушло с площадки: запрошенная сумма вниз до точности и шага вывода (transfers::floored).
    pub sent: Decimal,
    /// Зачислено на получателе.
    pub credited: Decimal,
    /// Затраты вывода не в котируемой монете (газ BNB кошелька DEX), USDT. None — площадка не сообщила или нет курса.
    pub fee_usd: Option<Decimal>,
    /// Почему затрата вывода не пересчитана в USDT (нет курса) — для хронологии. None — пересчитана или её нет.
    pub fee_note: Option<String>,
}

impl Relayed {
    /// Что делает: состояние части «вернулись» по итогу перегона. Принимает: запрошенную сумму, место части, куда.
    /// Возвращает: UsdtReturn::Done с sent и fee_usd. Ошибок нет.
    pub fn done(&self, amount: Decimal, spot: impl Into<Spot>, to: VenueId) -> UsdtReturn {
        let Spot { at: from, no } = spot.into();
        UsdtReturn::Done {
            amount,
            credited: self.credited,
            from,
            to,
            sent: Some(self.sent),
            fee_usd: self.fee_usd,
            cur: None,
            no,
            cost: None,
            swaps: vec![],
            rest: None,
        }
    }

    /// Что делает: хвост строки хронологии — затраты возврата и пересчёт газа. Принимает: монету возврата (аудит
    /// Base/Ethereum: venue.quote_asset площадки, откуда возврат — quote_unit::of). Возвращает: строку («» — нечего
    /// добавить). Ошибок нет.
    pub fn tail(&self, unit: &str) -> String {
        let cost = self.sent - self.credited + self.fee_usd.unwrap_or_default();
        let mut t = format!(
            "; затраты возврата {} {unit} — в итоге сделки",
            cost.round_dp(6)
        );
        if let Some(n) = &self.fee_note {
            t.push_str(&format!("; {n}"));
        }
        t
    }
}

/// Что делает: затраты одной части возврата. Принимает: часть. Возвращает: Some — «вернулись» (sent или amount −
/// credited + fee_usd) и «перегнано вручную» с ответом человека (решение 236, дополнение п. 2: amount − credited —
/// ушло с площадки сумма части, зачислено — ответ); None — другие состояния (идёт, ждёт повтора, не вернулись,
/// перегнано вручную без ответа). Ошибок нет.
pub fn part_cost(p: &UsdtReturn) -> Option<Decimal> {
    match p {
        UsdtReturn::Manual {
            amount,
            credited: Some(c),
            ..
        } => Some(*amount - *c),
        UsdtReturn::Done {
            amount,
            credited,
            sent,
            fee_usd,
            ..
        } => Some(sent.unwrap_or(*amount) - *credited + fee_usd.unwrap_or_default()),
        UsdtReturn::Manual { credited: None, .. }
        | UsdtReturn::Pending { .. }
        | UsdtReturn::Retrying { .. }
        | UsdtReturn::Converting { .. }
        | UsdtReturn::NotReturned { .. } => None,
    }
}

/// Решение 770: те же затраты в валюте сети. Посчитанное при завершении шага (Done.cost) — готовое. Иначе ушло — по K отправителя, пришло — по K
/// получателя, оба — из снимка сделки. Снимка нет — part_cost. K нет — None: затраты неизвестны. Ошибок нет.
pub(super) fn value(d: &Deal, p: &UsdtReturn) -> Option<Decimal> {
    let Some(cash) = &d.cash else {
        return part_cost(p);
    };
    let (out, got, from, to, fee) = match p {
        UsdtReturn::Done { cost: Some(c), .. } => return Some(*c),
        UsdtReturn::Done { amount, credited, from, to, sent, fee_usd, .. } => (sent.unwrap_or(*amount), *credited, from, to, *fee_usd),
        UsdtReturn::Manual { amount, credited: Some(c), at, to, .. } => (*amount, *c, at, to, None),
        UsdtReturn::Manual { credited: None, .. }
        | UsdtReturn::Pending { .. }
        | UsdtReturn::Retrying { .. }
        | UsdtReturn::Converting { .. }
        | UsdtReturn::NotReturned { .. } => return None,
    };
    let cur = match p.cur() {
        Some(c) => c,
        None => cash.name(from, &crate::core::types::Cash::Base).ok()?,
    };
    let (out, got) = (cash.to_unit(from, cur, out).ok()?, cash.to_unit(to, cur, got).ok()?);
    Some(out - got + fee.unwrap_or_default())
}

/// Решение 770: шаг части закончен, а сама часть — нет. Снимка валют у сделки нет — шагов у неё не бывает. Ошибок нет.
pub(super) fn step(d: &mut Deal, spot: &Spot, cost: Decimal, swap: Option<SwapDone>) {
    if let Some(cash) = d.cash.as_mut() {
        cash.steps.push(ReturnStep { at: spot.at.clone(), no: spot.no, cost, swap });
    }
}

/// Решение 770: часть вернулась — её завершённые шаги переходят в неё: затраты в Done.cost, обмены в Done.swaps. Затраты самой части неизвестны (нет K) — шаги
/// остаются списком и считаются из него. Принимает: сделку, новое состояние части (ещё не записанное). Ошибок нет.
pub(super) fn fold(d: &mut Deal, state: &mut UsdtReturn) {
    let (spot, own) = (state.spot(), value(d, state));
    let (UsdtReturn::Done { cost, swaps, .. }, Some(own), Some(cash)) = (state, own, d.cash.as_mut()) else {
        return;
    };
    let (mine, others): (Vec<ReturnStep>, Vec<ReturnStep>) = std::mem::take(&mut cash.steps).into_iter().partition(|x| x.at == spot.at && x.no == spot.no);
    cash.steps = others;
    if mine.is_empty() {
        return;
    }
    *cost = Some(own + mine.iter().map(|x| x.cost).sum::<Decimal>());
    swaps.splice(0..0, mine.into_iter().filter_map(|x| x.swap));
}

/// Что делает: известные затраты возврата сделки — сумма по частям «вернулись»; решение 394 (ревью 3, Б1) — плюс
/// затраты уже дошедших кусков общего возврата группы (DealGroup.pieces: остаток ещё идёт или не вернулся; без группы —
/// как раньше); решение 770 — плюс завершённые шаги незаконченных частей (DealCash.steps). Принимает: сделку. Ошибок нет.
pub fn known(d: &Deal) -> Decimal {
    let parts: Decimal = super::cash_return_parts::all(d)
        .into_iter()
        .filter_map(|p| value(d, p))
        .sum();
    let steps: Decimal = d.cash.iter().flat_map(|c| &c.steps).map(|x| x.cost).sum();
    let parts = parts + steps;
    parts + pieces(d) + shift(d)
}

/// Затраты дошедших кусков незаконченных частей. Со снимком валют (решение 770) — в валюте сети: ушло по K отправителя, пришло по K получателя. Ошибок нет.
fn pieces(d: &Deal) -> Decimal {
    let Some(g) = d.group.as_ref() else { return Decimal::ZERO };
    let one = |p: &PiecesDone, spot: Option<Spot>| {
        let Some(spot) = spot.filter(|_| d.cash.is_some()) else { return p.cost() };
        let done = UsdtReturn::Done {
            amount: p.amount,
            credited: p.credited,
            to: d.direction.buy_on.clone(),
            sent: Some(p.sent),
            fee_usd: p.fee_usd,
            cur: super::cash_return_parts::part(d, &spot).and_then(UsdtReturn::cur).map(str::to_string),
            from: spot.at,
            no: spot.no,
            cost: None,
            swaps: vec![],
            rest: None,
        };
        value(d, &done).unwrap_or_default()
    };
    let first = g.pieces.iter().map(|p| one(p, d.usdt_return.as_ref().map(UsdtReturn::spot)));
    let others = g.other_pieces.iter().map(|x| one(&x.done, Some(Spot { at: x.at.clone(), no: x.no })));
    first.chain(others).sum()
}

/// Решение 770: выручка остальных сделок общего возврата записана по их K, а затраты возврата посчитаны по K этой сделки: разница — в затраты, один раз, когда возврат
/// закончен и его затраты известны. Считается заново при каждом вызове: повтор, куски и перезапуск её не удваивают. Ошибок нет.
fn shift(d: &Deal) -> Decimal {
    shifted(d).map_or(Decimal::ZERO, |(booked, mine)| booked - mine)
}

/// Выручка остальных сделок общего возврата: сколько записано по их K и сколько выходит по K этой. Площадка — та, где группа продаёт: первой у сделки бывает и часть на площадке
/// покупки, а K у бирж разные. None — поправки нет или возврат не закончен. Ошибок нет.
fn shifted(d: &Deal) -> Option<(Decimal, Decimal)> {
    let (sum, booked) = d.group.as_ref().and_then(|g| g.sum.as_ref().zip(g.booked))?;
    let all = super::cash_return_parts::all(d);
    let over = !all.is_empty() && all.iter().all(|p| p.finished() && value(d, p).is_some());
    let mine = super::deal_cash::value_in(d, &d.direction.sell_on, sum.cur.as_deref(), sum.usdt).ok().filter(|_| over)?;
    Some((booked, mine))
}

/// Из чего сложились затраты возврата сделки со снимком валют, кроме самого вывода: (обмены валют, пересчёт выручки других сделок группы). Для текста. Ошибок нет.
pub(super) fn named(d: &Deal) -> (Decimal, Decimal) {
    let Some(cash) = d.cash.as_ref() else { return Default::default() };
    let value = |x: &SwapDone| Some(cash.to_unit(&x.at, &x.give, x.given).ok()? - cash.to_unit(&x.at, &x.take, x.got).ok()? + x.fee);
    let steps = cash.steps.iter().filter_map(|x| x.swap.as_ref());
    let done = super::cash_return_parts::all(d).into_iter().flat_map(|p| if let UsdtReturn::Done { swaps, .. } = p { swaps.as_slice() } else { &[] });
    (steps.chain(done).filter_map(value).sum(), shift(d))
}

/// Что делает: возврат ещё идёт — есть часть «идёт» или «ждёт повтора»; решение 770: и пока выручка меняется на другую валюту. Принимает: сделку. Ошибок нет.
pub fn in_progress(d: &Deal) -> bool {
    super::cash_return_parts::all(d)
        .iter()
        .any(|p| p.in_progress())
}

/// Что делает: части без известной стоимости возврата («не вернулись», «перегнано вручную» без ответа человека —
/// решение 236, дополнение п. 2). Ошибок нет.
pub fn unknown_parts(d: &Deal) -> usize {
    super::cash_return_parts::all(d)
        .iter()
        .filter(|p| match p {
            UsdtReturn::NotReturned { .. } | UsdtReturn::Manual { credited: None, .. } => true,
            UsdtReturn::Manual { credited: Some(_), .. }
            | UsdtReturn::Pending { .. }
            | UsdtReturn::Retrying { .. }
            | UsdtReturn::Converting { .. }
            | UsdtReturn::Done { .. } => false,
        })
        .count()
}

/// Что делает: вносит известные затраты возврата в итог закрытой сделки (идемпотентно: вычитается только разница с
/// уже учтённым return_cost_usd). Принимает: сделку. Возвращает: на сколько выросли затраты (итог уменьшен на столько;
/// 0 — без изменений, итога нет или частей нет). Ошибок нет.
pub fn apply(d: &mut Deal) -> Decimal {
    if d.result_usd.is_none() || super::cash_return_parts::all(d).is_empty() {
        return Decimal::ZERO;
    }
    let k = known(d);
    let delta = k - d.return_cost_usd.unwrap_or_default();
    if let Some(r) = d.result_usd.as_mut() {
        *r -= delta;
    }
    d.return_cost_usd = Some(k);
    told(d);
    delta
}

/// Поправка на K других сделок группы вошла в итог — строка о ней в хронологию, одна. Ошибок нет.
fn told(d: &mut Deal) {
    const HEAD: &str = "Общий возврат группы: выручка сделок ";
    let Some((booked, mine)) = shifted(d).filter(|(booked, mine)| booked != mine) else { return };
    let (Some(sum), Some(cash)) = (d.group.as_ref().and_then(|g| g.sum.as_ref()), d.cash.as_ref()) else { return };
    if d.timeline.iter().any(|(_, t)| t.starts_with(HEAD)) {
        return;
    }
    let show = |x: Decimal| crate::notify::human::amount(x, &cash.unit);
    let how = if booked > mine { "в затраты этой сделки" } else { "в плюс этой сделке" };
    let text = format!("{HEAD}{} записана по их курсам на {}, по курсу этой сделки она — {}: разница {} — {how}", sum.deals.join(", "), show(booked), show(mine), show((booked - mine).abs()));
    d.note(text);
}

/// Что делает: после роста затрат возврата закрытой сделки — итог дня (daily::settle с −delta: сделка уже закрыта,
/// оценки нет — это поправка факта), статистика монеты, журнал. Принимает: ядро, сделку (итог уже исправлен), рост
/// затрат. Ошибок нет.
pub async fn after(core: &Core, d: &Deal, delta: Decimal) {
    if delta.is_zero() {
        return;
    }
    let mut x = d.clone();
    // Решение 257: поправка в итог дня и её начисление — в учёт сделки (копия x не сохраняется).
    let trip = super::deal_book::settle_closed(core, &mut x, -delta).await;
    booked(core, d, delta).await;
    super::daily_commit::announce(core, &trip).await;
}

/// Статистика монеты и строка журнала о выросших затратах возврата. Принимает: как after. Ошибок нет.
async fn booked(core: &Core, d: &Deal, delta: Decimal) {
    super::gas_stats::record_result(core, &d.direction.asset, -delta).await;
    let text = format!(
        "Сделка {}: затраты возврата {} {} — вычтены из итога сделки, итог {} USDT",
        d.id,
        delta.round_dp(6),
        // Аудит Base/Ethereum: монета площадки выручки (quote_unit.rs).
        super::quote_unit::of(core, &d.at),
        d.result_usd.unwrap_or_default().round_dp(4)
    );
    core.inner
        .deps
        .log(Level::Info, "core.usdt_return", Some(&d.at.0), text, None)
        .await;
}

/// Что делает: затрата вывода USDT не в котируемой монете → USDT (газ BNB кошелька — по живой цене, fills::usdt_in).
/// Решение 770: у сделки со снимком валют — в валюту сети по её K. Принимает: ядро, ID перегона (чья сделка), площадку-отправителя, котируемую монету, затрату вывода (None — площадка не сообщила).
/// Возвращает: Some(USDT); None — затраты нет или она в котируемой монете (уже в sent − credited).
/// Ошибки: текст — нет живой цены валюты затраты.
pub async fn fee_usd(
    core: &Core,
    id: &str,
    venue: &VenueId,
    quote: &str,
    fee: Option<&Cost>,
) -> Result<Option<Decimal>, String> {
    let Some(c) = fee.filter(|c| !c.amount.is_zero() && c.asset != quote) else {
        return Ok(None);
    };
    let unit = super::deal_cash::unit_of_relay(core, id);
    // Цена монеты возврата — ONE — верна, только когда она и есть валюта сети: иначе её цена — живая, через K сделки.
    let coin = if unit.as_ref().is_none_or(|u| u.d() == quote) { quote } else { "" };
    super::fills::usdt_in(core, venue, coin, Decimal::ONE, c, unit.as_ref())
        .await
        .map(Some)
}
