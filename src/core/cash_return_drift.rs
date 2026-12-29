//! Файл: core/cash_return_drift.rs
//! Что делает: решение 770 (критик П2.1, М5; критик П2.2, О1) — возврат выручки уходит только в той валюте, в которой она получена.
//! Перегон отправляет основную валюту биржи (cash_return.rs route_asset), а после отката на прежнюю сборку её могли сменить.
//! - новая часть при заданном списке валют (отметка venue.quote_base_fixed у биржи выручки или биржи покупки) сразу подписывается валютой
//!   продажи (sign; валюта — cash_return_sold.rs); однозначного ответа нет — «не вернулись», решает человек;
//! - часть с подписью: валюта — нынешняя основная → идёт, а при расхождении у биржи покупки ждёт; валюта — из отметки, а основную
//!   сменили → ждёт исправления настройки; другая → «не вернулись» (перегон не основной валюты — П6.4);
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
use crate::settings::venue_quotes::{KEY, base, drift, fixed};

use super::cash_return_parts as parts;
use super::cash_return_state::{self as st, UsdtReturn};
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

/// Можно ли отправить часть. Принимает: ядро, id сделки, площадку части. Части нет — Go: дальше её не найдёт и отправка. База читается
/// только у части без подписи на бирже с отметкой. Ошибок нет: история не прочитана — Never, «Перегнать» спросит снова.
pub async fn verdict(core: &Core, deal: &str, at: &VenueId) -> Verdict {
    let found = lk(&core.inner.deals).get(deal).and_then(|d| Some((d.clone(), parts::get(d, Some(at))?.clone())));
    let Some((d, part)) = found else { return Verdict::Go };
    let s = &core.inner.deps.settings;
    let main = fixed(s, &at.0);
    let to = match &part {
        UsdtReturn::Pending { to, .. } | UsdtReturn::Retrying { to, .. } => to,
        _ => &d.direction.buy_on,
    };
    if let Some(cur) = part.cur() {
        // Биржа покупки разошлась с отметкой — перегон откажет до вывода: ждём, как у части без подписи, повторы целы (критик П2.3, М1).
        let wait = |why: String| Verdict::Wait(format!("{why}; деньги не отправлены"));
        if current(core, at).as_deref() == Some(cur) {
            return drift(s, &to.0).map_or(Verdict::Go, wait);
        }
        return match drift(s, &at.0).filter(|_| main.as_deref() == Some(cur)) {
            Some(why) => wait(why),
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
pub(super) async fn press(core: &Core, deal: &str, at: &VenueId) -> Option<String> {
    match verdict(core, deal, at).await {
        Verdict::Never(Some(cur), _) if current(core, at).as_ref() == Some(&cur) => {
            if let Some(d) = lk(&core.inner.deals).get_mut(deal) {
                parts::sign(d, at, Some(cur));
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

/// Ждёт, пока часть «ждёт повтора» можно отправлять: просыпается от изменения настроек. Причина — в состояние части (экран) и хронологию,
/// один раз на смену текста. Возвращает: false — отправлять нельзя: часть стала «не вернулись» или программа закрывается. Ошибок нет.
pub(super) async fn settled(core: &Core, deal: &str, at: &VenueId) -> bool {
    // Подписка — до чтения: изменение между чтением и ожиданием не теряется.
    let mut rx = core.inner.deps.settings.subscribe();
    let mut told: Option<String> = None;
    loop {
        match verdict(core, deal, at).await {
            Verdict::Go => return true,
            Verdict::Never(cur, why) => {
                let amount = super::cash_return_attempt::retrying(core, deal, at).map(|p| p.0);
                if let Some(amount) = amount {
                    stop(core, deal, amount, at, cur, &why).await;
                }
                return false;
            }
            Verdict::Wait(why) if told.as_ref() != Some(&why) => {
                hold(core, deal, at, &why).await;
                told = Some(why);
            }
            Verdict::Wait(_) => {}
        }
        if let Err(RecvError::Closed) = rx.recv().await {
            return false;
        }
    }
}

/// «Не вернулись»: сам бот часть не отправит. Валюта выручки известна — подпись в часть, чтобы её называли и тексты. Ошибок нет.
pub(super) async fn stop(core: &Core, deal: &str, amount: Decimal, at: &VenueId, cur: Option<String>, why: &str) {
    if let Some(d) = lk(&core.inner.deals).get_mut(deal) {
        parts::sign(d, at, cur);
    }
    st::mark_not_returned(core, deal, amount, at, st::Why::unsent(why)).await;
}

/// Причина остановки — в состояние части «ждёт повтора»; сумма, площадки и счёт повторов прежние. Ошибок нет.
async fn hold(core: &Core, deal: &str, at: &VenueId, text: &str) {
    let part = lk(&core.inner.deals).get(deal).and_then(|d| parts::get(d, Some(at)).cloned());
    if let Some(mut state @ UsdtReturn::Retrying { .. }) = part {
        // Ту же причину уже записала первая попытка (cash_return_job.rs) — второй строки в хронологии нет.
        if let UsdtReturn::Retrying { why, .. } = &mut state {
            if why == text {
                return;
            }
            text.clone_into(why);
        }
        st::set(core, deal, state, &format!("Возврат USDT стоит: {text}")).await;
    }
}
