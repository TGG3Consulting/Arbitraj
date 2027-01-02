//! Файл: core/cash_swap/again.rs
//! Что делает: решение 770, П7.3, часть 3 — прежние ордера обмена, о которых решили «не было» (DealCash.priors). Спрашивают о них по событию, а не по кругу:
//! - новый обмен встал, потому что денег нет (stopped): их мог забрать прежний, которого не увидели. Нашёлся — обмен снова ждёт его (hand.rs back); не нашёлся — строка остаётся, ждём денег;
//! - у части новый итог или её обмен кончился (start): нашёлся — человеку извещение с суммой, в сделку строка, учёт не меняется: поменяли ли деньги дважды, сказано там же; не нашёлся или спросить
//!   нечем — строка снята, в хронологии почему.
//!
//! Повторяют только сбой — с паузой опроса; ключи под паролем ждут события. После перезапуска — run.rs resume.
//! Кто вызывает: run.rs, settle.rs (start, heard), send.rs (stopped). От чего зависит: resolve.rs (whose), hand.rs (back), wallet.rs (clear), run.rs (pause, poll), wake.rs, ledger.rs.
//! Настройки: через run.rs — risk.outcome_poll_s, venue.order_poll_ms.

use std::sync::Arc;
use std::time::Duration;

use chrono::{TimeDelta, Utc};

use crate::core::cash_return_parts as parts;
use crate::core::cash_return_state::{Change, Prior, Swap, UsdtReturn};
use crate::core::engine::{Core, lk};
use crate::core::types::TradeResult;
use crate::core::{dex_account, ledger, outcome_resolve};
use crate::gateway::contract::Venue;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::order_proof::{OrderFound, OwnOrder};
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::hand::{back, prior};
use super::resolve::{Whose, whose};
use super::run::{Key, LOG, client, pause, poll, read};
use super::wake::{Ask, Event};

/// Ищет прежние ордера сделки, о которых пора спросить (due). Уже ищут — ничего. Ошибок нет.
pub(super) fn start(core: &Core, deal: &str) {
    if due(core, deal).is_empty() || !core.inner.swaps.seek(deal) {
        return;
    }
    let (core, deal) = (core.clone(), deal.to_string());
    tokio::spawn(async move {
        loop {
            let (s, on) = (&core.inner.swaps, [Event::Secrets]);
            let ticket = s.ticket(&on);
            let all = due(&core, &deal);
            let Some(first) = all.first() else { break };
            let mut locked = true;
            for x in &all {
                match look(&core, &deal, x).await {
                    End::Found(r) => came(&core, &deal, x, &r).await,
                    End::Gone(why) => lost(&core, &deal, x, &why).await,
                    End::Again => locked = false,
                    End::Locked => {}
                }
            }
            if due(&core, &deal).is_empty() {
                continue;
            }
            if locked {
                s.until(&ticket, &on, None).await;
            } else {
                pause(&core, &first.at).await;
            }
        }
        core.inner.swaps.sought(&deal);
        // Строка могла созреть, пока задача кончалась.
        start(&core, &deal);
    });
}

/// После перезапуска. Ошибок нет.
pub(super) fn resume(core: &Core) {
    let all: Vec<String> = lk(&core.inner.deals).values().filter(|d| d.cash.as_ref().is_some_and(|c| !c.priors.is_empty())).map(|d| d.id.clone()).collect();
    all.iter().for_each(|id| start(core, id));
}

/// Строки, о которых пора спросить: у части есть новый итог или её обмен кончился. До того прежний уже проверен при нажатии, а у кошелька — и перед новым ордером. Ошибок нет.
fn due(core: &Core, deal: &str) -> Vec<Prior> {
    let all = lk(&core.inner.deals).get(deal).and_then(|d| Some(d.cash.as_ref()?.priors.clone())).unwrap_or_default();
    let waits = |x: &Prior| read(core, &key(deal, x)).is_some_and(|c| c.at == x.at && c.give == x.give && c.given == x.given);
    all.into_iter().filter(|x| !waits(x)).collect()
}

/// Что с прежним ордером, пока нового ещё нет.
pub(super) enum Old {
    /// Он есть: обмен снова ждёт его.
    Back,
    /// Не нашёлся, спрошен раньше или его и не было.
    Absent,
    /// Не узнали: спросить через столько. None — по событию.
    Unsure(Option<Duration>),
}

/// Новому обмену денег не хватает — совсем или на весь остаток: `why` — с нынешней суммой. Их мог забрать прежний, которого не увидели. Один вопрос на остановку: новая — другая сумма; не чаще паузы опроса. Ошибок нет.
pub(super) async fn stopped(core: &Core, key: &Key, c: &Change, why: &str) -> Old {
    let Some(x) = prior(core, key, c) else { return Old::Absent };
    let (place, every) = ((key.deal.clone(), key.spot.clone()), poll(core, &c.at));
    let wait = match core.inner.swaps.stop(&place, why, every) {
        Ask::No => return Old::Absent,
        Ask::In(wait) => return Old::Unsure(Some(wait)),
        Ask::Now => every,
    };
    let (there, again) = if super::send::on_wallet(core, &x.at) {
        match super::wallet::clear(core, key, c).await {
            Ok(there) => (!there, false),
            Err(_) => (false, true),
        }
    } else {
        match look(core, &key.deal, &x).await {
            End::Found(_) => (back(core, key, &x, "прежний ордер всё-таки исполнился").await, false),
            End::Gone(_) => (false, false),
            // Ждём ключей: они будят обмен и сами.
            End::Locked => {
                core.inner.swaps.unanswered(&place);
                return Old::Unsure(None);
            }
            End::Again => (false, true),
        }
    };
    if there {
        return Old::Back;
    }
    if again {
        core.inner.swaps.unanswered(&place);
        return Old::Unsure(wait);
    }
    Old::Absent
}

/// Чем кончился один вопрос о строке.
enum End {
    Found(Box<TradeResult>),
    /// Не исполнился, не нашёлся или спросить больше нечем: почему.
    Gone(String),
    /// Сбой: спросить ещё.
    Again,
    /// Ключи закрыты паролем.
    Locked,
}

fn key(deal: &str, x: &Prior) -> Key {
    Key { deal: deal.to_string(), spot: x.spot() }
}

async fn venue(core: &Core, deal: &str, x: &Prior) -> Result<Arc<dyn Venue>, GatewayError> {
    if !super::send::on_wallet(core, &x.at) {
        return core.inner.deps.gw.get(&x.at).await;
    }
    dex_account::venue_deal(core, deal, &x.at).await.map_err(|why| GatewayError::new(ErrorCode::VenueNotConnected, Some(x.at.clone()), why))
}

/// Один вопрос о строке. Ошибок нет.
async fn look(core: &Core, deal: &str, x: &Prior) -> End {
    let gone = |why: &str| End::Gone(why.to_string());
    let Swap::Sent { req, pending, order_id, at, account, .. } = &x.sent else { return gone("он не отправлен") };
    let Ok(v) = venue(core, deal, x).await else { return End::Again };
    let mut by = order_id.as_ref().map_or_else(|| (**pending).clone(), |id| pending.with_ref(id));
    let whose = whose(v.as_ref(), account.as_ref(), client(&x.sent).unwrap_or_default());
    if matches!(whose, Whose::Locked) {
        return End::Locked;
    }
    if super::send::on_wallet(core, &x.at) {
        // Уход с кошелька бот проверил и при нажатии, и перед новым обменом. Хеш виден с любого адреса.
        if by.venue_ref.is_none() {
            return gone("хеша у бота нет, искать не по чему");
        }
    } else {
        if matches!(whose, Whose::Other) {
            return gone("ключ биржи сменён после отправки, на другом счёте его не найти");
        }
        // Память биржи вышла — её ответы о таком ID больше ничего не значат.
        if v.order_proof().is_some_and(|p| Utc::now() >= *at + TimeDelta::milliseconds(i64::try_from(p.memory_ms).unwrap_or(i64::MAX / 2))) {
            return gone("биржа уже не помнит такие ID ордеров");
        }
        match v.find_order(&by, *at).await {
            Ok(OrderFound::There(id)) => by = by.with_ref(&id),
            Ok(OrderFound::Absent) => return gone("биржа такого ордера не знает"),
            // Такого ответа у неё нет: простое чтение, где сбой отличим от «не найден». Номер известен — ищут по нему.
            Err(e) if e.code == ErrorCode::NotApplicable && by.venue_ref.is_none() => match v.own_order(&by).await {
                Ok(OwnOrder::There(id)) => by = by.with_ref(&id),
                Ok(OwnOrder::Absent) => return gone("биржа такого ордера не знает"),
                Ok(OwnOrder::Unnamed(words)) => return gone(&words),
                // Нет и его — остаётся общий поиск ниже: сбой виден и в нём.
                Err(e) if e.code == ErrorCode::NotApplicable => {}
                Err(_) => return End::Again,
            },
            Err(e) if e.code == ErrorCode::NotApplicable => {}
            Err(_) => return End::Again,
        }
    }
    match v.resolve_trade((**req).clone(), &by).await {
        Ok(Some(r)) if !r.filled_qty.is_zero() => End::Found(Box::new(r)),
        Ok(Some(_)) => gone("он не исполнился"),
        Ok(None) => gone("его нет"),
        Err(e) if outcome_resolve::definitive(&e) || e.code == ErrorCode::NotApplicable => gone(&e.message),
        Err(_) => End::Again,
    }
}

/// Прежний не нашёлся: строка снята, в сделке — почему. Ошибок нет.
async fn lost(core: &Core, deal: &str, x: &Prior, why: &str) {
    if drop_row(core, deal, x).await {
        let text = format!("Прежний ордер обмена {} на {} не нашёлся: {why} — бот больше не ищет", client(&x.sent).unwrap_or_default(), h::venue(&x.at.0));
        core.inner.deps.log(Level::Info, LOG, Some(&x.at.0), format!("Сделка {deal}: {text}"), None).await;
        crate::core::cash_return_attempt::note(core, deal, &text).await;
    }
}

/// Возвращает: строка была. Ошибок нет.
async fn drop_row(core: &Core, deal: &str, x: &Prior) -> bool {
    let had = lk(&core.inner.deals).get_mut(deal).and_then(|d| d.cash.as_mut()).is_some_and(|cash| {
        let n = cash.priors.len();
        cash.priors.retain(|p| p != x);
        cash.priors.len() < n
    });
    ledger::save_now(core, deal).await;
    had
}

/// Был ли у части после ответа человека новый обмен тех же денег: отдано больше, чем до прежнего ордера. Нет — маршрут сменился или часть закрыл человек. Ошибок нет.
fn anew(core: &Core, deal: &str, x: &Prior) -> bool {
    let deals = lk(&core.inner.deals);
    let Some(d) = deals.get(deal) else { return false };
    let (spot, part) = (x.spot(), parts::part(d, &x.spot()));
    let now = part.and_then(|p| p.swap()).is_some_and(|c| c.at == x.at && c.give == x.give && c.given > x.given);
    let steps = d.cash.iter().flat_map(|c| &c.steps).filter(|s| s.at == spot.at && s.no == spot.no).filter_map(|s| s.swap.as_ref());
    now || steps.chain(part.into_iter().flat_map(UsdtReturn::swaps)).any(|s| s.at == x.at && s.give == x.give && s.given > x.given)
}

/// Прежний ордер исполнился. Нового ещё нет — обмен снова ждёт прежний, и его итог идёт в учёт обычным путём. Иначе — извещение и строка хронологии, учёт прежний: новый обмен был — деньги поменяны
/// дважды, не было (маршрут сменился, часть закрыл человек) — обмен один, но учёт о нём не знает. Ошибок нет.
async fn came(core: &Core, deal: &str, x: &Prior, r: &TradeResult) {
    if back(core, &key(deal, x), x, "прежний ордер всё-таки исполнился").await {
        return;
    }
    let (at, id) = (&x.at, client(&x.sent).unwrap_or_default());
    let (out, got, _) = super::settle::sums(r, &x.give, &x.take);
    let what = if anew(core, deal, x) { "Деньги поменяны дважды, в учёт сделки он не вошёл" } else { "Нового обмена не было, а учёт сделки об этом не знает" };
    let text = format!(
        "Прежний обмен на {} всё-таки исполнился: {} → {} (ордер {id}, {}). {what} — сверьте остатки",
        h::venue(&at.0),
        h::amount(out, &x.give),
        h::amount(got, &x.take),
        r.venue_ref
    );
    // Итог мог прийти сразу двумя путями, а сказать надо один раз: говорит тот, кто снял строку.
    if !drop_row(core, deal, x).await {
        return;
    }
    core.inner.deps.log(Level::Error, LOG, Some(&at.0), format!("Сделка {deal}: {text}"), None).await;
    crate::core::cash_return_attempt::note(core, deal, &text).await;
    let tg = h::Msg::event("usdt.swap_waits").line("Нашёлся прежний обмен").reason(&text).line("учёт не изменён").id(deal).render();
    core.inner.deps.notify("usdt.swap_waits", Some(&at.0), &tg).await;
}

/// Итог ордера `sent` пришёл, когда часть уже занята другим: его искала и задача обмена (settle.rs). Это прежний ордер — как came; иначе его итог уже в учёте. Ошибок нет.
pub(super) async fn heard(core: &Core, key: &Key, sent: &Change, r: &TradeResult) {
    let id = client(&sent.step);
    let all = lk(&core.inner.deals).get(&key.deal).and_then(|d| Some(d.cash.as_ref()?.priors.clone())).unwrap_or_default();
    let found = all.into_iter().find(|x| x.spot() == key.spot && client(&x.sent) == id);
    if let Some(x) = found {
        came(core, &key.deal, &x, r).await;
    }
}
