//! Файл: core/cash_return_drift.rs
//! Что делает: решение 770 (критик П2.1, М5; критик П2.2, О1) — возврат выручки уходит только в той валюте, в которой она получена.
//! Перегон отправляет основную валюту биржи (cash_return.rs route_asset), а после отката на прежнюю сборку её могли сменить.
//! - новая часть при заданном списке валют (отметка venue.quote_base_fixed у биржи выручки или биржи покупки) сразу подписывается валютой
//!   продажи (sign; валюта — cash_return_sold.rs); однозначного ответа нет — «не вернулись», решает человек;
//! - часть с подписью: валюта — нынешняя основная → идёт, а при расхождении у биржи покупки ждёт; валюта — из отметки, а основную
//!   сменили → ждёт исправления настройки; другая → идёт в своей валюте, если обе площадки знают её по снимку сделки (Deal.cash) или по нынешнему списку: валюту могли
//!   убрать из списка после покупки, а выручка в ней уже есть; иначе «не вернулись»;
//! - адрес валюты ещё не известен (бот только запущен) — повтор ждёт пересборку справочника, попытка не потрачена;
//! - такой же вывод другой части мог уйти, а номера у него нет — ждёт решения о нём (cash_return_twin.rs);
//! - часть без подписи (старая запись, прежняя сборка): выручка в валюте отметки → идёт, при расхождении ждёт; в другой или неясно →
//!   «не вернулись», сама не уходит и после исправления: «300 USDT» ушли бы как 300 USDC.
//!
//! Ждёт — состояние «ждёт повтора» с причиной на экране сделки, счёт повторов не растёт; настройку исправили — возврат идёт сам, и после
//! перезапуска тоже. Списка у биржи не было — отметки нет, всё как раньше, база не читается.
//! Кто вызывает: cash_return_deal.rs (sign), cash_return_job.rs и cash_return_retry.rs (verdict, settled, stop), cash_return_attempt.rs и
//! cash_return_pieces.rs (verdict перед самой отправкой), manual_cash.rs («Перегнать»). От чего зависит: cash_return_sold.rs,
//! cash_return_parts.rs, cash_return_state.rs, settings/venue_quotes.rs, settings/store.rs (подписка на изменения).
//! Настройки: venue.quote_asset, отметка основной валюты — только чтение.

use rust_decimal::Decimal;
use tokio::sync::broadcast::error::RecvError;

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::settings::venue_quotes::{KEY, base, drift, fixed, is_set};

use super::cash_return_parts::{self as parts, Spot};
use super::cash_return_state as st;
use super::cash_return_twin as twin;
use super::cash_swap::wake::{Event, Ticket};
use super::deal::Deal;
use super::engine::{Core, lk};

/// Что делать с частью сейчас.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Отправлять.
    Go,
    /// Ждать исправления настройки; причина.
    Wait(String),
    /// Сам бот не отправит; валюта выручки (None — неясна), причина.
    Never(Option<String>, String),
}

impl Verdict {
    /// Причина, почему отправлять нельзя. None — можно. Ошибок нет.
    pub fn refusal(self) -> Option<String> {
        match self {
            Self::Go => None,
            Self::Wait(why) | Self::Never(_, why) => Some(why),
        }
    }
}

/// Можно ли отправить часть. Принимает: ядро, id сделки, место части. Части нет — Go: дальше её не найдёт и отправка. База читается
/// только у части без подписи на бирже с отметкой. Ошибок нет: история не прочитана — Never, «Перегнать» спросит снова.
pub async fn verdict(core: &Core, deal: &str, spot: &Spot) -> Verdict {
    let at = &spot.at;
    let found = lk(&core.inner.deals).get(deal).and_then(|d| Some((d.clone(), parts::part(d, spot)?.clone())));
    let Some((d, part)) = found else { return Verdict::Go };
    let s = &core.inner.deps.settings;
    let main = fixed(s, &at.0);
    let to = part.way().map_or(&d.direction.buy_on, |(_, to)| to);
    if let Some(cur) = part.cur() {
        if own(core, &d, (at, to), Some(cur)).is_some() {
            return twin_of(core, &d, spot, to, (cur, part.amount())).map_or(Verdict::Go, Verdict::Wait);
        }
        // Биржа покупки разошлась с отметкой — перегон откажет до вывода: ждём, как у части без подписи, повторы целы (критик П2.3, М1).
        let wait = |why: String| Verdict::Wait(format!("{why}; деньги не отправлены"));
        if current(core, at).as_deref() == Some(cur) {
            return drift(s, &to.0).map_or(Verdict::Go, wait);
        }
        return match drift(s, &at.0).filter(|_| main.as_deref() == Some(cur)) {
            Some(why) => wait(why),
            None if holds(core, &d, at, cur) => {
                let why = format!(
                    "{}: {cur} нет ни в списке валют биржи, ни в записи сделки — везти туда {cur} нельзя. Бот эти деньги сам не отправит: переведите сами и отметьте \
                     «Перегнано вручную»",
                    to.0
                );
                Verdict::Never(Some(cur.into()), why)
            }
            None => Verdict::Never(Some(cur.into()), foreign(core, at, cur)),
        };
    }
    if let Some(main) = main {
        match super::cash_return_sold::currency(core, &d, at, &[]).await {
            Ok(cur) if cur == main => {}
            Ok(cur) => {
                let why = foreign(core, at, &cur);
                return Verdict::Never(Some(cur), why);
            }
            Err(e) => return Verdict::Never(None, unclear(at, &e)),
        }
    }
    match [at, to].into_iter().find_map(|v| drift(s, &v.0)) {
        Some(why) => Verdict::Wait(format!("{why}; валюта возврата в записи не названа — деньги не отправлены")),
        None => Verdict::Go,
    }
}

/// Знает ли площадка эту валюту: по снимку сделки, а без него — по нынешнему списку валют, если он не разошёлся с отметкой. Только память. Ошибок нет.
fn holds(core: &Core, d: &Deal, at: &VenueId, cur: &str) -> bool {
    if let Some(cash) = &d.cash {
        return cash.main.iter().any(|(v, m)| v == at && m == cur) || cash.k.iter().any(|x| &x.venue == at && x.cur == cur);
    }
    let s = &core.inner.deps.settings;
    is_set(s, &at.0) && drift(s, &at.0).is_none() && super::quotes::known(core, at).iter().any(|c| c == cur)
}

/// В какой валюте часть едет сама: названная в ней — если её держат обе стороны. None — основной валютой биржи, прежним путём и с прежними отказами: у бота, чей список
/// валют сняли, подпись бывает, а везти он умеет только валюту сети. Принимает: ядро, сделку, откуда, куда, подпись части. Ошибок нет.
pub(super) fn own(core: &Core, d: &Deal, (from, to): (&VenueId, &VenueId), cur: Option<&str>) -> Option<String> {
    cur.filter(|c| holds(core, d, from, c) && holds(core, d, to, c)).map(str::to_string)
}

/// Такой же вывод другой части, о котором неизвестно, ушёл ли он. Маршрута сейчас нет — причину назовёт сама попытка. Ошибок нет.
fn twin_of(core: &Core, d: &Deal, spot: &Spot, to: &VenueId, (cur, amount): (&str, Decimal)) -> Option<String> {
    d.cash.as_ref()?;
    let own = super::cex_net::Own::Coin(super::cex_net::of_deal(&core.inner.deps.settings, d));
    let asset = super::cash_return::route_in(core, &spot.at, to, own, Some(cur)).ok()?;
    let acc = super::dex_account::of(core, d).ok()?;
    let wire = twin::wire(core, (&spot.at, to), acc.as_ref(), &asset, amount);
    twin::unclear(core, &(d.id.clone(), spot.clone()), &wire, &asset)
}

/// Основная валюта биржи сейчас — её отправит перегон. None — не задана. Ошибок нет.
fn current(core: &Core, at: &VenueId) -> Option<String> {
    base(&core.inner.deps.settings, At { venue: Some(&at.0), coin: None }).ok()
}

/// Причина «выручка не в той валюте, которую бот отправил бы»: биржа, обе валюты, что делать. Ошибок нет.
fn foreign(core: &Core, at: &VenueId, cur: &str) -> String {
    let now = current(core, at).unwrap_or_else(|| "не задана".into());
    let main = fixed(&core.inner.deps.settings, &at.0).map(|m| format!(", старые записи биржи — в {m}")).unwrap_or_default();
    if now == cur {
        // Только часть без подписи: в валюте её записи бот ошибиться не может, но сам её не шлёт (критик П2.2, О1).
        return format!(
            "{}: выручка получена в {cur}{main}, а в самой записи валюта не названа. Бот эти деньги сам не отправит: «Перегнать» отправит \
             {cur}, пока основная валюта биржи ({KEY}) — {cur}, или переведите {cur} сами и отметьте «Перегнано вручную»",
            at.0
        );
    }
    format!(
        "{}: выручка получена в {cur}, а основная валюта биржи ({KEY}) — {now}{main}. Бот эти деньги сам не отправит: переведите {cur} сами и \
         отметьте «Перегнано вручную»",
        at.0
    )
}

/// Причина «валюта выручки неясна»: биржа, что известно, что делать. Ошибок нет.
fn unclear(at: &VenueId, e: &str) -> String {
    format!(
        "{}: в какой валюте получена выручка, неясно — {e}. Бот эти деньги сам не отправит: проверьте счёт на {}, переведите сами и отметьте \
         «Перегнано вручную»",
        at.0, at.0
    )
}

/// «Перегнать»: причина отказа. None — можно: выручка в нынешней основной валюте биржи или расхождения нет. Валюта выручки известна из
/// истории, а в записи не названа — подписывает часть: отправка сверит её ещё раз (cash_return_attempt.rs). Ошибок нет.
pub(super) async fn press(core: &Core, deal: &str, spot: &Spot) -> Option<String> {
    match verdict(core, deal, spot).await {
        Verdict::Never(Some(cur), _) if current(core, &spot.at).as_ref() == Some(&cur) => {
            if let Some(d) = lk(&core.inner.deals).get_mut(deal) {
                parts::sign(d, spot, Some(cur));
            }
            None
        }
        other => other.refusal(),
    }
}

/// Подпись новой части. Принимает: ядро, сделку, откуда, куда, ID остальных сделок общего возврата группы. Возвращает: тикер валюты
/// выручки; None — списка валют ни у одной из бирж не было, запись как раньше. Ошибки: причина — валюта неясна, перегон не начинать.
pub(super) async fn sign(core: &Core, d: &Deal, from: &VenueId, to: &VenueId, with: &[String]) -> Result<Option<String>, String> {
    let s = &core.inner.deps.settings;
    if fixed(s, &from.0).is_none() && fixed(s, &to.0).is_none() {
        return Ok(None);
    }
    super::cash_return_sold::currency(core, d, from, with).await.map(Some).map_err(|e| unclear(from, &e))
}

/// Был ли список валют у одной из бирж возврата. Только память. Ошибок нет.
pub(super) fn marked(core: &Core, from: &VenueId, to: &VenueId) -> bool {
    let s = &core.inner.deps.settings;
    fixed(s, &from.0).is_some() || fixed(s, &to.0).is_some()
}

/// Пересборка справочника.
const REBUILT: [Event; 1] = [Event::Pairs];

/// Почему части сейчас нечем назвать валюту бирже: её адрес не известен. None — известен. Ошибок нет.
fn unaddressed(core: &Core, deal: &str, spot: &Spot) -> Option<String> {
    let d = lk(&core.inner.deals).get(deal).cloned()?;
    let part = parts::part(&d, spot)?;
    let to = part.way().map_or(&d.direction.buy_on, |(_, to)| to);
    super::cash_return_unasked::address(core, &d, (&spot.at, to), part.cur()).err()
}

/// Человеку: адреса так и нет. Одно уведомление на часть и причину — правило общее с ждущими маршрута (cash_return_unasked.rs tell). Ошибок нет.
async fn call(core: &Core, deal: &str, spot: &Spot, why: &str) {
    let found = lk(&core.inner.deals).get(deal).cloned();
    let Some(d) = found else { return };
    let Some(part) = parts::part(&d, spot) else { return };
    let to = part.way().map_or(&d.direction.buy_on, |(_, to)| to);
    Box::pin(super::cash_return_unasked::tell(core, &d, (spot, to), part.amount(), why, true)).await;
}

/// Ждёт, пока часть «ждёт повтора» можно отправлять: просыпается от изменения настроек, а у сделки со снимком валют — и от записи сделок и пересборки справочника. Причина — в состояние части (экран) и хронологию,
/// один раз на смену текста. Возвращает: false — отправлять нельзя: часть стала «не вернулись» или программа закрывается. Ошибок нет.
pub(super) async fn settled(core: &Core, deal: &str, spot: &Spot) -> bool {
    // Подписка — до чтения: изменение между чтением и ожиданием не теряется.
    let mut rx = core.inner.deps.settings.subscribe();
    let mut told: Option<String> = None;
    // Решение 770: у сделки со снимком валют часть ждёт и решения о другой части — его несёт запись любой сделки.
    let listed = lk(&core.inner.deals).get(deal).is_some_and(|d| d.cash.is_some());
    let swaps = &core.inner.swaps;
    let _here = listed.then(|| swaps.here());
    // Отметка перед просьбой о пересборке: адреса нет и после неё — сам он не появится.
    let mut asked: Option<Ticket> = None;
    loop {
        let ticket = listed.then(|| swaps.ticket(&REBUILT));
        let moved = core.inner.cash_twins.moved.notified();
        tokio::pin!(moved);
        moved.as_mut().enable();
        let mut now = verdict(core, deal, spot).await;
        // Решение 770: адресов валют после перезапуска ещё нет — попытка сгорела бы зря. Их ставит пересборка справочника: просим её один раз и ждём; нет и после неё — человеку одно уведомление.
        // Прошла ли она — до вопроса об адресе: пересборка между ними позвала бы человека зря.
        let rebuilt = asked.as_ref().is_some_and(|before| swaps.passed(before, &REBUILT));
        if listed
            && now == Verdict::Go
            && let Some(why) = unaddressed(core, deal, spot)
        {
            now = Verdict::Wait(format!("{why}; деньги не отправлены"));
            if asked.is_none() {
                asked = Some(swaps.ticket(&REBUILT));
                core.request_rebuild();
            } else if rebuilt {
                call(core, deal, spot, &why).await;
            }
        }
        match now {
            Verdict::Go => return true,
            Verdict::Never(cur, why) => {
                let amount = super::cash_return_attempt::retrying(core, deal, spot).map(|p| p.0);
                if let Some(amount) = amount {
                    stop(core, deal, amount, spot, cur, &why, st::If::Any).await;
                }
                return false;
            }
            Verdict::Wait(why) if told.as_ref() != Some(&why) => {
                hold(core, deal, spot, &why).await;
                told = Some(why);
            }
            Verdict::Wait(_) => {}
        }
        let again = async {
            match &ticket {
                Some(ticket) => swaps.until(ticket, &REBUILT, None).await,
                None => std::future::pending().await,
            }
        };
        let closed = tokio::select! {
            x = rx.recv() => matches!(x, Err(RecvError::Closed)),
            () = moved, if listed => false,
            () = again => false,
        };
        if closed {
            return false;
        }
    }
}

/// «Не вернулись»: сам бот часть не отправит. Валюта выручки известна — подпись в часть, чтобы её называли и тексты. Ошибок нет.
pub(super) async fn stop(core: &Core, deal: &str, amount: Decimal, spot: &Spot, cur: Option<String>, why: &str, now: st::If) {
    if let Some(d) = lk(&core.inner.deals).get_mut(deal).filter(|d| now == st::If::Any || parts::part(d, spot).is_some_and(|p| p.unasked().is_some())) {
        parts::sign(d, spot, cur);
    }
    st::lost(core, deal, amount, spot.clone(), st::Why::unsent(why), now).await;
}

/// Причина остановки — в состояние части «ждёт повтора»; сумма, площадки и счёт повторов прежние. Ошибок нет.
async fn hold(core: &Core, deal: &str, spot: &Spot, text: &str) {
    let part = lk(&core.inner.deals).get(deal).and_then(|d| parts::part(d, spot).cloned());
    // Ту же причину уже записала первая попытка (cash_return_job.rs) — второй строки в хронологии нет.
    if let Some(mut state) = part
        && state.new_reason(text)
    {
        st::set(core, deal, state, &format!("Возврат USDT стоит: {text}")).await;
    }
}
