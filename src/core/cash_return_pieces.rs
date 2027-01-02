//! Файл: core/cash_return_pieces.rs
//! Что делает: решение 394 (ревью 3 t179, Б1) — общий возврат USDT группы докупки несколькими выводами, когда сумма
//! выше максимума вывода площадки (coin_group_flush.rs pieces). Было (840f2557): k перегонов (Job) стартовали сразу, а
//! учёт хранит одну часть на площадку (cash_return_parts::put) — куски затирали друг друга: «вернулись» одного куска
//! стирал «ждёт повтора» или «не вернулись» другого (USDT остаются на площадке, бот молчит), затраты — одного куска,
//! перезапуск — «не вернулись» только на один кусок; у кусков был один ID «<сделка>u». Теперь:
//! - куски уходят ПО ОЧЕРЕДИ в одной задаче перегона и ОДНОЙ части учёта; следующий — только после итога предыдущего
//!   (relay_try возвращает итог после зачисления на площадке покупки — transfers::send_as);
//! - у каждого куска свой ID вывода «<сделка>up<номер>» (один вывод — «<сделка>u», как раньше; повторы —
//!   «<сделка>u<номер>», ручной «Перегнать» — «<сделка>m<мс>…»); адаптеры бирж ставят в начало ID метку попытки (мс);
//! - кусок дошёл: итог дошедших — DealGroup.pieces (их затраты сразу в итоге сделки, deal_return_cost::known), часть
//!   учёта — «идёт» на остаток; запись сохраняется — перезапуск посреди кусков: «не вернулись» на точный остаток
//!   (cash_return_state/restart.rs), дошедшее учтено;
//! - дошли все — часть «вернулись» на всю сумму: ушло, зачислено и газ — суммы по кускам (комиссия вывода каждого
//!   куска — в итоге сделки, записка 269, п. 14);
//! - кусок не дошёл (отказ площадки, исход неизвестен, нет данных) — «не вернулись» на точный остаток (этот кусок и не
//!   начатые) со страховкой: журнал core.usdt_not_returned, Telegram usdt.not_returned, запись с кнопками на «Ручное
//!   управление». Повторов у кусков нет (повтор ищет часть по площадке и шлёт её сумму одним выводом — выше
//!   максимума): решает человек.
//!
//! Ревью 4 (Н8): «Перегнать» остатка после сбоя куска — если остаток выше максимума вывода, теми же кусками по очереди
//! (start_manual, из manual_cash.rs); сумма — дошедшее + остаток, номера кусков продолжаются, у ID — метка «m<мс>».
//! Решение 731: вывод закрыт биржей до известного срока — кусок ждёт его конца (withdraw_closed_cash.rs).
//! Решение 770: основная валюта биржи — не та, в которой получена выручка: остаток «ждёт повтора» и продолжается кусками сам
//! (cash_return_drift.rs, cash_return_retry.rs), дошедшие куски не повторяются.
//! Кто вызывает: cash_return_job.rs (Job с кусками), manual_cash.rs и cash_return_retry.rs (start_manual); ok / failed — ещё тесты.
//! От чего зависит: cash_return.rs (relay_try), cash_return_state.rs, cash_return_parts.rs, deal_return_cost.rs,
//! deal_closed.rs, group_notice.rs, ledger.rs (save), deal_group.rs.
//! Настройки: нет (максимум вывода — справочник сетей площадки, coin_group_flush.rs).

use rust_decimal::Decimal;

use crate::core::types::VenueId;

use super::cash_return::Who;
use super::cash_return_job::{Guard, Job};
use super::cash_return_parts::Spot;
use super::cash_return_state::commit::commit;
use super::cash_return_state::{self as st, UsdtReturn};
use super::deal::Deal;
use super::deal_group::{PartPieces, PiecesDone};
use super::deal_return_cost::Relayed;
use super::engine::{Core, lk};

/// Что делает: ID вывода куска (номер с 1) общего возврата сделки. Принимает: ID сделки, метку попытки («» — шаг
/// закрытия, «m<мс>» — «Перегнать»), номер. У части с номером вместо ID сделки — он же с номером (relay_owner.rs relay_id). Ошибок нет.
pub fn piece_id(deal: &str, tag: &str, n: usize) -> String {
    format!("{deal}{tag}up{n}")
}

/// Метка попытки «m<мс>» для ID вывода («Перегнать», продолжение кусков). Ошибок нет.
pub(super) fn tag() -> String {
    format!("m{}", chrono::Utc::now().timestamp_millis().rem_euclid(1_000_000))
}

/// Дошедшие куски части. У первой части сделки — DealGroup.pieces, у остальных свой счёт: иначе куски двух частей смешались бы. None — кусков не было. Ошибок нет.
pub(super) fn of<'a>(d: &'a Deal, spot: &Spot) -> Option<&'a PiecesDone> {
    let g = d.group.as_ref()?;
    if first(d, spot) {
        return g.pieces.as_ref();
    }
    g.other_pieces.iter().find(|x| x.at == spot.at && x.no == spot.no).map(|x| &x.done)
}

/// Первая ли это часть сделки (или пока единственная). Ошибок нет.
fn first(d: &Deal, spot: &Spot) -> bool {
    d.usdt_return.as_ref().is_none_or(|p| p.spot() == *spot)
}

/// Записать счёт кусков части; None — снять. Ошибок нет.
fn keep(d: &mut Deal, spot: &Spot, done: Option<PiecesDone>) {
    let first = first(d, spot);
    let Some(g) = d.group.as_mut() else { return };
    if first {
        g.pieces = done;
        return;
    }
    g.other_pieces.retain(|x| x.at != spot.at || x.no != spot.no);
    g.other_pieces.extend(done.map(|done| PartPieces { at: spot.at.clone(), no: spot.no, done }));
}

/// Что делает: кусок дошёл — его итог в DealGroup.pieces; дошли все (остаток 0) — часть «вернулись» на всю сумму с
/// суммами по кускам, DealGroup.pieces снимается; иначе часть «идёт» на остаток. Принимает: сделку (с группой),
/// (откуда, куда), сумму общего возврата, сумму куска, итог перегона куска. Возвращает: остаток. Ошибок нет.
pub fn ok(
    d: &mut Deal,
    (spot, to): (impl Into<Spot>, &VenueId),
    total: Decimal,
    piece: Decimal,
    r: &Relayed,
) -> Decimal {
    let spot = spot.into();
    let mut acc = of(d, &spot).cloned().unwrap_or_default();
    acc.n += 1;
    acc.amount += piece;
    // Решение 770: дома нужна другая валюта — кусок меняется своей частью, и затраты перевода у неё; здесь остаётся счёт кусков.
    let left = (total - acc.amount).max(Decimal::ZERO);
    if super::cash_return_came::piece(d, (&spot, to), piece, !left.is_zero(), r) {
        if !left.is_zero() {
            super::cash_return_parts::put(d, UsdtReturn::start(left, &spot, to.clone(), None));
        }
        keep(d, &spot, (!left.is_zero()).then_some(acc));
        return left;
    }
    acc.sent += r.sent;
    acc.credited += r.credited;
    acc.fee_usd = match (acc.fee_usd, r.fee_usd) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or_default() + b.unwrap_or_default()),
    };
    let rest = (total - acc.amount).max(Decimal::ZERO);
    let (state, kept) = if rest.is_zero() {
        let done = UsdtReturn::Done {
            amount: acc.amount,
            credited: acc.credited,
            from: spot.at.clone(),
            to: to.clone(),
            sent: Some(acc.sent),
            fee_usd: acc.fee_usd,
            cur: None,
            no: spot.no,
            cost: None,
            swaps: vec![],
            rest: None,
        };
        (done, None)
    } else {
        let wait = UsdtReturn::start(rest, &spot, to.clone(), None);
        (wait, Some(acc))
    };
    keep(d, &spot, kept);
    super::cash_return_parts::put(d, state);
    rest
}

/// Что делает: кусок не дошёл — «не вернулись» на остаток (этот кусок и не начатые; дошедшие учтены в DealGroup.pieces),
/// строка в хронологию. Принимает: сделку, откуда, сумму общего возврата, причину, валюту сети (решение 530).
/// Возвращает: остаток. Ошибок нет.
pub fn failed(d: &mut Deal, spot: impl Into<Spot>, total: Decimal, why: st::Why, u: &str) -> Decimal {
    let spot = spot.into();
    let done = of(d, &spot).map_or(Decimal::ZERO, |p| p.amount);
    let rest = total - done;
    d.note(st::not_returned_text(&d.id, rest, &spot.at, why, u));
    super::cash_return_parts::put(d, why.state(rest, spot));
    rest
}

/// Что делает: куски общего возврата по очереди (порядок — в шапке); страховка задачи (Guard) держит остаток. Сумма
/// общего возврата — уже дошедшее (DealGroup.pieces; у «Перегнать» после сбоя куска) + куски этой задачи; номера
/// кусков продолжают дошедшие. Принимает: ядро, перегон с кусками, страховку. Ошибок нет: сбой куска — «не вернулись»
/// на остаток со страховкой.
pub(super) async fn run(core: &Core, job: &Job, guard: &mut Guard) {
    let (base, done_n) = lk(&core.inner.deals)
        .get(&job.deal)
        .and_then(|d| of(d, &job.from))
        .map_or((Decimal::ZERO, 0), |p| (p.amount, p.n as usize));
    let rem: Decimal = job.pieces.iter().copied().sum();
    let total = base + rem;
    let k = done_n + job.pieces.len();
    let way = (&job.from, &job.to);
    // Решение 533: куски сделки биржа ↔ биржа — по сети сделки (Job.coin).
    let cargo = super::cash_return::Cargo { own: super::cex_net::Own::Coin(job.coin.as_ref()), cur: job.cur.as_deref() };
    let mut sent = Decimal::ZERO;
    for (i, piece) in job.pieces.iter().copied().enumerate() {
        let no = done_n + i + 1;
        let id = piece_id(&super::relay_owner::relay_id(&job.deal, job.from.no, ""), &job.tag, no);
        super::withdraw_closed_cash::opened(core, &way.0.at, &format!("Возврат USDT {id}")).await;
        // Решение 770: основную валюту биржи сменили между кусками — остаток ждёт её (продолжит cash_return_retry.rs) или решает человек.
        use super::cash_return_drift::Verdict;
        match Box::pin(super::cash_return_drift::verdict(core, &job.deal, way.0)).await {
            Verdict::Go => {}
            Verdict::Wait(why) => {
                guard.done = true;
                return super::cash_return_job::wait(core, &job.deal, rem - sent, way, &why, st::If::Any).await;
            }
            Verdict::Never(cur, why) => {
                guard.done = true;
                return super::cash_return_drift::stop(core, &job.deal, rem - sent, way.0, cur, &why, st::If::Any).await;
            }
        }
        // Решение 587: у сделки с вводом человека — сначала запись в базу, повтор только видимых денег (human_hold.rs).
        let one = Box::pin(super::cash_return::relay_try(core, &id, &way.0.at, way.1, job.acc.as_ref(), piece, cargo, job.who));
        let res = Box::pin(super::manual_own::human_hold::watched(core, &job.deal, way.0, one)).await;
        match res {
            Ok(r) => {
                sent += piece;
                guard.amount = rem - sent;
                let note = format!(
                    "{} вернулись: кусок {no} из {k} — {piece} {} → {}, зачислено {}{} (решение 394)",
                    job.cur.as_deref().unwrap_or("USDT"),
                    job.from.at.0,
                    job.to.0,
                    r.credited,
                    r.tail(&job.cur.clone().unwrap_or_else(|| super::quote_unit::of(core, &job.from.at)))
                );
                commit(core, &job.deal, |d| {
                    d.note(note);
                    ok(d, way, total, piece, &r)
                })
                .await;
                super::cash_return_came::swaps(core, &job.deal);
            }
            Err(e) => {
                guard.done = true;
                let unknown = if st::doubt::maybe(&e) {
                    "; исход этого куска неизвестен — перевод мог уйти, проверьте обе площадки"
                } else {
                    ""
                };
                let why = format!(
                    "общий возврат группы: кусок {no} из {k} ({piece}) не дошёл: {e}{unknown}; остаток не отправлен"
                );
                let told = commit(core, &job.deal, |d| {
                    let u = super::proceeds_ledger::unit_in(core, d, way.0);
                    let (text, maybe) = st::settle(d, way.0, st::Why::of(&why, &e));
                    let rest = failed(d, way.0, total, st::Why { text: &text, maybe }, &u);
                    (rest, text, maybe)
                })
                .await;
                let (rest, text, maybe) = told.unwrap_or_else(|| (rem - sent, why.clone(), st::doubt::maybe(&e)));
                st::alarm(core, &job.deal, rest, way.0, st::Why { text: &text, maybe }).await;
                return;
            }
        }
    }
    guard.done = true;
}

/// Что делает: ревью 4 t179, Н8 — «Перегнать» остатка общего возврата группы (часть уже «идёт» на `amount`, её
/// поставил manual_cash.rs): остаток выше максимума вывода площадки — теми же кусками по очереди (run), а не одним
/// выводом с заведомым отказом площадки. Только у сделки с группой; перегон запрещён правилом биржа ↔ биржа, нет
/// кошелька или кусок один — false (вызывающий делает обычную попытку, она и сообщит причину). Принимает: ядро, ID
/// сделки, сумму, откуда, куда, метку попытки, кто просит. Возвращает: true — куски запущены. Ошибок нет.
pub(super) fn start_manual(
    core: &Core,
    deal: &str,
    amount: Decimal,
    (spot, to): (&Spot, &VenueId),
    tag: &str,
    who: Who,
) -> bool {
    let from = &spot.at;
    let Some(d) = lk(&core.inner.deals)
        .get(deal)
        .filter(|x| x.group.is_some())
        .cloned()
    else {
        return false;
    };
    if super::cash_return_deal::return_block(core, &d, from, to).is_some() {
        return false;
    }
    let net = super::cex_net::of_deal(&core.inner.deps.settings, &d);
    let own = super::cex_net::Own::Coin(net);
    let cur = super::cash_return_drift::own(core, &d, (from, to), super::cash_return_parts::part(&d, spot).and_then(UsdtReturn::cur));
    let cargo = super::cash_return::Cargo { own, cur: cur.as_deref() };
    let (_, split) = super::coin_group_flush::return_parts(core, from, to, amount, cargo);
    let Ok(acc) = super::dex_account::of(core, &d) else {
        return false;
    };
    if split.len() < 2 {
        return false;
    }
    Job {
        deal: deal.to_string(),
        amount,
        from: spot.clone(),
        to: to.clone(),
        acc,
        pieces: split.into_iter().map(|(_, a)| a).collect(),
        tag: tag.to_string(),
        coin: net.cloned(),
        cur,
        first: super::cash_return_job::First::Nothing,
        lead: None,
        who,
    }
    .start(core);
    true
}
