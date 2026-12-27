//! Файл: core/withdraw_recovery/pass.rs
//! Что делает: один заход сверки (решение 695) под замком счёта: свежие Spot и Funding → правило proof.rs → вести дальше, перевести
//! Funding → Spot или ждать с числами на карточке.
//! Перевод: автоматика — один раз на карточку, отметка пишется в базу до запроса (обрыв или перезапуск не дадут второго); кнопка — снова, если
//! свежее чтение опять видит монеты на Funding, а на Spot не хватает. Перевод идёт между своими счетами и не больше недостающего.
//! Пока идёт запрос, сделку может закрыть человек («Продано вручную»), поэтому её запись правится только на месте и только пока она ждёт.
//! Кто вызывает: withdraw_recovery.rs. От чего зависит: money.rs, proof.rs, text.rs, go.rs, manual.rs, manual_own/stop_wait.rs, to_trading.rs,
//! dex_account.rs, venue_ticker.rs, ledger.rs, wakes.rs. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::manual_own::stop_wait;
use crate::core::types::{Asset, VenueId};
use crate::core::{dex_account, ledger, manual, to_trading, venue_ticker};
use crate::notify::human as hu;

use super::proof::{Verdict, gather, judge};
use super::{go, money, text, wakes};

/// Чем кончился заход.
pub(super) enum Out {
    /// Перевод Funding → Spot принят — читать ещё раз.
    Moved,
    End(Result<String, String>),
}

fn over() -> Out {
    Out::End(Ok("Проверка уже завершена".into()))
}

/// Площадка и монета алерта сверки; None — его уже нет. Ошибок нет.
fn place(core: &Core, id: &str) -> Option<(VenueId, Asset)> {
    let alerts = lk(&core.inner.alerts);
    let (a, _) = alerts.get(id).filter(|(a, _)| a.balance_recovery.is_some())?;
    Some((a.venue.clone(), a.asset.clone()))
}

/// Один заход (шапка). Принимает: ядро, id алерта, нажал ли человек, ключ счёта для продолжения. Ошибок нет: они в Out::End.
pub(super) async fn pass(core: &Core, id: &str, hand: bool, signer: Option<&str>) -> Out {
    let Some((venue, asset)) = place(core, id) else {
        return over();
    };
    let _guard = money::turn(&venue, &asset).await;
    // Пока ждали, алерт мог взять другой: кнопка, событие, человек.
    let entry = lk(&core.inner.alerts).get(id).map(|(a, _)| (a.deal_id.clone(), a.balance_recovery));
    let Some((deal_id, Some(state))) = entry else {
        return over();
    };
    let live = lk(&core.inner.deals).get(&deal_id).filter(|d| d.step == Step::WaitingHuman).cloned();
    let Some(deal) = live else {
        lk(&core.inner.alerts).remove(id);
        manual::persist(core).await;
        return Out::End(Ok("Сделка уже сменила состояние, проверка закрыта".into()));
    };
    let sent = stop_wait::sent();
    let gw = match dex_account::venue_of(core, &deal, &venue).await {
        Ok(gw) => gw,
        Err(e) => return Out::End(Err(e)),
    };
    let ticker = venue_ticker::on_venue(core, &asset, &venue);
    let (got, funding) = match money::read(gw.as_ref(), &ticker).await {
        Ok(x) => x,
        Err(e) => {
            // На карточке — без ответа биржи; причину видит нажавший.
            show(core, id, &text::unread(&deal)).await;
            return Out::End(Err(format!("Баланс {} не прочитан: {e}", hu::venue(&venue.0))));
        }
    };
    let facts = gather(core, &deal, &venue, got, &sent);
    wakes::awaits(id, facts.buying);
    let verdict = judge(&facts);
    match verdict {
        Verdict::Go => return Out::End(go::onward(core, id, &deal, signer).await),
        Verdict::Move(need) if hand || !state.funding_move_started => {
            if !mark(core, id, true) {
                return over();
            }
            if let Err(e) = manual::save_alerts(core).await {
                mark(core, id, state.funding_move_started);
                return Out::End(Err(format!("Не сохранена проверка баланса, перевода нет: {e}")));
            }
            match to_trading::move_from(gw.as_ref(), &funding, &ticker, need).await {
                Ok(t) => {
                    note(core, &deal, need, &t).await;
                    return Out::Moved;
                }
                Err(e) => note(core, &deal, need, &e).await,
            }
        }
        Verdict::Move(_) | Verdict::Wait => {}
    }
    let card = text::card(&deal, &facts, matches!(verdict, Verdict::Move(_)));
    show(core, id, &card).await;
    Out::End(Err(card))
}

/// Отметка «перевод начат» на карточке. Возвращает: false — карточки уже нет. Ошибок нет.
fn mark(core: &Core, id: &str, started: bool) -> bool {
    let mut alerts = lk(&core.inner.alerts);
    let state = alerts.get_mut(id).and_then(|(a, _)| a.balance_recovery.as_mut());
    state.map(|s| s.funding_move_started = started).is_some()
}

/// Строка о переводе — в живую запись сделки, если она всё ещё ждёт (шапка). Ошибок нет: база — в журнал.
async fn note(core: &Core, deal: &Deal, qty: Decimal, text: &str) {
    let ours = {
        let mut deals = lk(&core.inner.deals);
        let live = deals.get_mut(&deal.id).filter(|d| d.step == Step::WaitingHuman);
        live.map(|d| d.note(format!("Перевод {qty} с Funding на Spot: {text}"))).is_some()
    };
    if ours {
        ledger::save_now(core, &deal.id).await;
    }
}

/// Новые числа — на карточку; те же — ничего. Ошибок нет.
async fn show(core: &Core, id: &str, card: &str) {
    let changed = {
        let mut alerts = lk(&core.inner.alerts);
        let alert = alerts.get_mut(id).map(|(a, _)| a).filter(|a| a.reason.as_deref() != Some(card));
        alert.map(|a| a.reason = Some(card.to_string())).is_some()
    };
    if changed {
        manual::persist(core).await;
    }
}
