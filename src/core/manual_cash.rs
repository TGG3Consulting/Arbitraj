//! Файл: core/manual_cash.rs
//! Что делает: «USDT не вернулись» на экране «Ручное управление» (решение 163, Тигран 05.11.2026): закрытая сделка,
//! чья выручка USDT не вернулась на площадку покупки (Deal.usdt_return = NotReturned: все повторы неудачны, исход
//! неизвестен, повторов нет), — запись с кнопками «Перегнать» (ещё одна попытка возврата той же командой ядра —
//! cash_return_attempt::attempt: сумма части) и «Перегнано вручную» (человек перевёл
//! сам: возврат помечается «вручную», в журнал — кто нажал; решение 236, дополнение п. 2 (техлид 09.11): бот спрашивает,
//! сколько USDT зачислено, — затраты возврата = сумма части − зачислено идут в итог сделки, как у «вернулись»; «-» —
//! не знает: затраты не входят, пометка). Кнопки «Продать» нет — уже продано. В Telegram запись
//! уходит тем же зеркалом экрана (событие manual.record, notify/mirror*.rs, решение 156). Повторное нажатие по уже
//! решённой записи — «проигнорирована», действие не повторяется.
//! Решения 521, 587: у «Продано вручную» «Перегнать» — для части, которую бот не повёз сам (ввод не подтверждён, денег не
//! видно, исход неизвестен): вся сумма — выручка бота и ввод человека; «Средства перегнаны» — это «Перегнано вручную».
//! Решение 227: запись — на каждую ЧАСТЬ возврата «не вернулись» (часть = площадка, где лежат USDT); «Перегнать» —
//! ровно сумма части (не свободный баланс), свободно меньше — попытка ничего не отправляет (кроме нехватки в пределах
//! допуска usdt.return_tolerance_usd — тогда свободный остаток, cash_return_attempt.rs).
//! Кто вызывает: core/manual_feed.rs (записи), core/commands.rs (команды UsdtRetry, UsdtReturnedManually),
//! core/manual_return.rs (Core::manual — таблица экрана; список сделок — Core::usdt_not_returned в manual_feed.rs).
//! От чего зависит: cash_return_attempt.rs, cash_return_pieces.rs (решение 394: остаток общего возврата группы выше
//! максимума вывода — кусками), cash_return_state.rs, manual_rows.rs (btn), deal.rs, ledger.rs,
//! deal_return_cost.rs (затраты «перегнано вручную»), manual_cash_credit.rs (кнопка с вводом и разбор ответа),
//! cash_return_claim.rs (занятость части на время команды).
//! Настройки: нет (повторы — usdt.return_retry_s, usdt.return_retries_max в cash_return_retry.rs).

use rust_decimal::Decimal;

use crate::core::types::{ManualAction as A, ManualRecord, RecordKind, VenueId};
use crate::gateway::urgency::{self, Urgency};
use crate::notify::human as hu;
use crate::storage::journal::Level;

use super::cash_return_parts::Spot;
use super::cash_return_state::{self as st, Button, Label, UsdtReturn, doubt};
use super::deal::Deal;
use super::engine::{Core, lk};
use super::manual_own::human_sale;

/// Записи «USDT не вернулись» сделки — по одной на каждую часть возврата в этом состоянии (решение 227). Принимает:
/// сделку. Возвращает: записи (пусто — ни одной такой части). Ошибок нет.
pub fn usdt_records(core: &Core, d: &Deal) -> Vec<ManualRecord> {
    super::cash_return_parts::all(d)
        .into_iter()
        .filter_map(|p| usdt_record(core, d, p))
        .collect()
}

/// Запись «USDT не вернулись» части с кнопками «Перегнать» и «Перегнано вручную». Решение 227: ключ записи и поле
/// deal_id команд — ключ части (cash_return_parts::key: первая часть — id сделки, остальные — «<id>@<площадка>»).
/// Принимает: ядро (монета площадки части — аудит Base/Ethereum, quote_unit.rs), сделку, часть. Возвращает: запись или
/// None — часть не в состоянии «не вернулись». Ошибок нет.
fn usdt_record(core: &Core, d: &Deal, part: &UsdtReturn) -> Option<ManualRecord> {
    let Label::Lost { amount, at, why } = part.label() else {
        return None;
    };
    let spot = part.spot();
    let key = super::cash_return_parts::key(d, &spot);
    let (id, v, to, sum) = (&d.id, &at.0, &d.direction.buy_on.0, amount.round_dp(4));
    let block = retry_block(d, at, &d.direction.buy_on);
    // Решение 770: часть называет свою валюту.
    let unit = part.cur().map_or_else(|| super::quote_unit::of(core, at), str::to_string);
    // Решение 587: у части с вводом «Продано вручную» вопрос называет ввод, вложенное в остаток и всю сумму.
    let own = human_sale::holder(d, &spot, &human_sale::main_of(core, at));
    let human = if own { super::manual_own::sold_back::retry(d, at, amount, &unit) } else { String::new() };
    // Решение 224: «Перегнать» недоступна — текст её не предлагает, только доступное.
    let maybe = doubt::maybe_sent(part).then(|| doubt::token(d, &spot));
    let mut todo = super::manual_cash_credit::retry_words(maybe.is_some()).1;
    // Решение 770: дойдёт меньше минимума депозита — «Перегнать» спросит второй раз, а совет другой.
    let small = super::manual_cash_credit::small(core, d, part);
    if small.is_some() && maybe.is_none() {
        todo = format!("{} — и нажмите «Перегнано вручную»; «Перегнать» пошлёт её как есть, со вторым подтверждением", super::cash_return::TOGETHER);
    }
    if block.is_some() {
        todo = format!("перевести {unit} на площадку покупки самим, затем нажать «Перегнано вручную»");
    }
    Some(ManualRecord {
        key: ManualRecord::key_of(RecordKind::UsdtReturn, &key),
        kind: RecordKind::UsdtReturn,
        object_id: key.clone(),
        deal_id: id.clone(),
        venue: v.clone(),
        // Решение 164: человеческий текст записи (тот же уходит в Telegram зеркалом экрана).
        text: hu::Msg::new(hu::STOP, format!("{unit} не вернулись на биржу"))
            .line(format!(
                "{} {}",
                hu::amount(amount, &unit),
                hu::route(v, to)
            ))
            .kv("Лежат на", hu::venue(v))
            // Решение 514: «Вложено» и «В итоге дня» — как у «Сделка остановлена»; монеты проданы — строки
            // «Прибыль/убыток сейчас» нет.
            .kv("Вложено", hu::usd(d.invested))
            .kv(
                "В итоге дня",
                d.provisional_usd
                    .map(hu::signed_usd)
                    .unwrap_or_else(|| "—".into()),
            )
            .reason(why)
            .todo(todo)
            .id(id)
            .render(),
        reason: crate::notify::reason::short(why),
        reason_full: why.to_string(),
        holders: Vec::new(),
        buttons: vec![
            super::manual_cash_credit::retry_button(&key, id, (v, to), (sum, &unit), &human, (maybe, small), block),
            super::manual_cash_credit::button(&key, id, (v, to), sum, &unit),
        ],
    })
}

/// Почему «Перегнать» недоступна. Решение 394: USDT сделки ушли общим возвратом группы докупки. USDT уже на площадке
/// покупки. Принимает: сделку, где лежат USDT, площадку покупки.
/// Возвращает: причину или None. Ошибок нет.
pub fn retry_block(d: &Deal, at: &VenueId, to: &VenueId) -> Option<String> {
    // Решение 394 (ревью 2 t179, Н1): USDT этой сделки ушли общим возвратом группы докупки — второго вывода нет.
    if let Some(x) = d.group.as_ref().and_then(|g| g.shared_in.as_ref()) {
        return Some(format!(
            "USDT этой сделки возвращены в составе общего возврата группы докупки в сделке {x} — «Перегнать» по ней не нужен"
        ));
    }
    // Решения 521, 587: после «Продано вручную» «Перегнать» доступна и для выручки человека — тем же путём (книга 577).
    (at == to).then(|| format!("USDT уже на площадке покупки {}", to.0))
}

/// Команды записи «USDT не вернулись». Принимает: ядро, действие, кто (commands::who). Возвращает: None — действие
/// не отсюда; Some(итог). Запись уже решена (повторное нажатие) — Ok «проигнорирована», действие не повторяется.
pub async fn command(core: &Core, a: &A, who: &str) -> Option<Result<String, String>> {
    let (deal, retry, usdt) = match a {
        A::UsdtRetry { deal_id, not_sent, small } => (deal_id, Some((*not_sent, *small)), None),
        A::UsdtReturnedManually { deal_id, usdt } => (deal_id, None, usdt.as_deref()),
        _ => return None,
    };
    // Решение 624: прошлый вывод дошёл — часть закрывается; не выяснен — второго не будет.
    if retry.is_some()
        && let Some(r) = st::restart::press::past(core, deal).await.transpose()
    {
        return Some(r);
    }
    // Решение 227: deal_id команды — ключ части («<id>» — первая, «<id>@<площадка>» — остальные).
    Some(match take(core, deal, who, retry, usdt).await {
        Ok(Some(t)) => Ok(t),
        Ok(None) => Ok(format!(
            "запись «USDT не вернулись» сделки {deal} уже решена или не существует — команда проигнорирована"
        )),
        Err(e) => Err(e),
    })
}

/// Под замком учёта: часть «не вернулись» → «идёт» («Перегнать», попытка — отдельной задачей) или → «вручную».
/// Принимает: ядро, ключ части (решение 227), кто, «Перегнать» (метка второго подтверждения, решение 611, и согласие на малую сумму, решение 770), ответ «сколько зачислено» («Перегнано вручную»,
/// решение 236, дополнение п. 2). Возвращает: Ok(Some(текст)) — выполнено; Ok(None) — записи нет; Err — кнопка
/// недоступна или ответ не принят (причина).
async fn take(
    core: &Core,
    key: &str,
    who: &str,
    press: Option<(Option<i64>, bool)>,
    usdt: Option<&str>,
) -> Result<Option<String>, String> {
    let (retry, (deal, part)) = (press.is_some(), super::cash_return_parts::parse(key));
    let spot = {
        let deals = lk(&core.inner.deals);
        let Some(d) = deals.get(deal) else {
            return Ok(None);
        };
        let Some(p) = super::cash_return_parts::by_key(d, part.as_ref()) else {
            return Ok(None);
        };
        p.spot()
    };
    // Вторая кнопка той же части, пока идёт эта, — отказ (cash_return_claim.rs).
    let _claim = super::cash_return_claim::claim(deal, &spot)?;
    // Решение 770: «Перегнать» отправляет основную валюту биржи — отказ, если выручка получена в другой или это неясно.
    let drifted = if retry { Box::pin(super::cash_return_drift::press(core, deal, &spot)).await } else { None };
    let mut credited = None;
    let mut delta = Decimal::ZERO;
    let at = &spot.at;
    // Решение 770: чем часть едет — тем и названа; основной валютой биржи — «USDT», как раньше.
    let name = {
        let d = lk(&core.inner.deals).get(deal).cloned();
        d.and_then(|d| super::cash_return_attempt::named(core, deal, &spot, &d.direction.buy_on)).unwrap_or_else(|| "USDT".into())
    };
    // Решение 770: минимум депозита получателя — до замка: справочники читаются без него.
    let small = {
        let d = lk(&core.inner.deals).get(deal).cloned().filter(|_| retry);
        d.and_then(|d| super::manual_cash_credit::small(core, &d, super::cash_return_parts::part(&d, &spot)?))
    };
    let (d, amount, to) = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(deal) else {
            return Ok(None);
        };
        let Some(p) = super::cash_return_parts::part(d, &spot).filter(|p| p.can_press(Button::Return)) else {
            return Ok(None);
        };
        let (mut amount, sent) = (p.amount(), doubt::maybe_sent(p));
        let to = d.direction.buy_on.clone();
        if retry {
            if sent && press.and_then(|p| p.0) != Some(doubt::token(d, &spot)) {
                return Err(super::manual_cash_credit::NEED.into());
            }
            if let Some(words) = small.filter(|_| !press.is_some_and(|p| p.1)) {
                return Err(super::manual_cash_credit::need_sure(&words));
            }
            if let Some(w) = retry_block(d, at, &to) {
                return Err(w);
            }
            if let Some(w) = drifted {
                return Err(w);
            }
            // Запись до решения 587 (usdt_return_skip): не больше выручки продаж бота на площадке части; его продаж там
            // нет — ровно введённая выручка человека (решение 521).
            let bot = super::cash_return_deal::amount_of(core, d, at);
            if d.usdt_return_skip.is_some() && d.cash.is_none() && bot > Decimal::ZERO {
                amount = amount.min(bot);
            }
            // Ревью 08.11: у старых сделок (до 227) — не больше своей выручки на площадке части.
            amount = super::cash_return_deal::own_cap(core, d, &spot, amount);
            // Решение 405 (ревью 6, Н1): новая попытка — записи «вывод принят» прошлых попыток этой площадки снять.
            super::cash_accepted::new_attempt(d, &spot);
            super::cash_return_parts::put(d, UsdtReturn::start(amount, &spot, to.clone(), None));
            d.note(format!(
                "«Перегнать» ({who}): ещё одна попытка возврата {name} {} → {}",
                at.0, to.0
            ));
        } else {
            credited = super::manual_cash_credit::parse(usdt, amount)?;
            super::cash_return_parts::put(d, UsdtReturn::by_hand(amount, &spot, to.clone(), who.to_string(), credited));
            // Решение 236, дополнение п. 2: затраты возврата = сумма части − зачислено — в итог (как «вернулись»).
            let cost = super::manual_cash_credit::cost_words(amount, credited);
            d.note(format!(
                "Перегнано вручную ({who}): {amount} {name} {} → {} — человек перевёл сам, запись «USDT не вернулись» закрыта; {cost}",
                at.0, to.0
            ));
            delta = super::deal_return_cost::apply(d);
        }
        (d.clone(), amount, to)
    };
    let refused = super::ledger::save_now(core, deal).await;
    super::deal_return_cost::after(core, &d, delta).await;
    // Решение 770: база не приняла запись — вывода нет: в базе часть всё ещё «не вернулись», и после перезапуска её отправили бы второй раз.
    if let Some(e) = refused.filter(|_| retry && d.cash.is_some()) {
        let why = human_sale::no_record(&e);
        st::mark_not_returned(core, deal, amount, &spot, st::Why::unsent(&why)).await;
        return Err(why);
    }
    let text = if retry {
        // Решение 394 (ревью 4 t179, Н8): остаток общего возврата группы выше максимума вывода — кусками по очереди
        // (cash_return_pieces.rs); иначе (и без группы — как раньше) — одна попытка.
        let tag = super::cash_return_pieces::tag();
        if !super::cash_return_pieces::start_manual(core, deal, amount, (&spot, &to), &tag, super::cash_return::Who::Human) {
            start(core, deal, amount, spot.clone(), to.clone(), who);
        }
        format!(
            "Сделка {deal}: перегон {name} {} → {} запущен (сумма части {})",
            at.0,
            to.0,
            amount.round_dp(4)
        )
    } else {
        let c = credited.map_or(
            " (зачисление не указано)".to_string(),
            |c| format!(", зачислено {c}, затраты возврата {}", amount - c),
        );
        format!(
            "Сделка {deal}: возврат {name} отмечен «перегнано вручную» ({who}), {} {name} {} → {}{c}",
            amount.round_dp(4),
            at.0,
            to.0
        )
    };
    core.inner
        .deps
        .log(Level::Info, "core.usdt_return", Some(&at.0), &text, None)
        .await;
    Ok(Some(text))
}

/// «Перегнать»: одна попытка отдельной задачей класса Trade; итог — в состояние сделки: вернулись или снова
/// «не вернулись» (запись вернётся на экран и в Telegram). Ошибок нет.
fn start(core: &Core, deal: &str, cap: Decimal, spot: Spot, to: VenueId, who: &str) {
    let (c, d, who) = (core.clone(), deal.to_string(), who.to_string());
    let tag = super::cash_return_pieces::tag();
    // Решение 177: ручная команда — сбой перегона не «ошибка площадки подряд» (risk_count.rs).
    tokio::spawn(urgency::scope(
        Urgency::Trade,
        super::risk_count::manual(async move {
            // Решение 201: ждать конец паузы площадки после 429 (patience_scope.rs).
            let res = super::patience_scope::with(
                &c,
                super::cash_return_attempt::attempt(&c, &d, cap, (&spot, &to), &tag, super::cash_return::Who::Human),
            )
            .await;
            match res {
                Ok((sent, r)) => {
                    let cur = super::cash_return_attempt::named(&c, &d, &spot, &to);
                    let t = format!(
                        "{} вернулись («Перегнать», {who}): {sent} {} → {}, зачислено {}{}",
                        cur.as_deref().unwrap_or("USDT"),
                        spot.at.0,
                        to.0,
                        r.credited,
                        r.tail(&cur.clone().unwrap_or_else(|| super::quote_unit::of(&c, &spot.at)))
                    );
                    // Решение 236: затраты возврата — в итог сделки (cash_return_state::set).
                    super::cash_return_came::came(&c, &d, (&spot, &to), sent, &r, &t).await;
                }
                Err(e) => {
                    let why = if doubt::maybe(&e) {
                        format!(
                            "«Перегнать»: исход перегона неизвестен ({e}) — проверьте обе площадки, перевод мог уйти"
                        )
                    } else {
                        format!("«Перегнать»: перегон не состоялся: {e}")
                    };
                    st::mark_not_returned(&c, &d, cap, &spot, st::Why::of(&why, &e)).await;
                }
            }
        }),
    ));
}
