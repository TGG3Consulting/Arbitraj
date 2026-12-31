//! Файл: core/cash_return_state/restart/close.rs
//! Что делает: решение 624 — итог вывода, прерванного перезапуском, в учёт сделки: «вернулись», «не ушёл» или «не доказано». Правка —
//! под замком учёта и только пока часть никто не решил (restart.rs unsolved). Затраты — в день вывода (commit.rs commit_past).
//! Кто вызывает: restart.rs, press.rs. От чего зависит: commit.rs, late.rs, trace.rs, cash_return_pieces.rs (ok), cash_accepted.rs,
//! transfer_watch.rs (release — карантин, поставленный этим переводом). Настройки: нет.

use rust_decimal::Decimal;

use crate::core::cash_return_parts::{Spot, put};
use crate::core::cash_return_came as came;
use crate::core::cash_return_pieces as pieces;
use crate::core::deal::Deal;
use crate::core::engine::Core;
use crate::notify::human as h;

use super::super::commit::commit_past;
use super::super::search::{Found, Lost};
use super::super::{CHECK, Why, late, not_returned_text, settle, trace};
use super::told::{Bad, Told};
use super::unsolved;

/// Итог вывода — в учёт. Часть за это время изменили — ничего: второй раз не засчитывается. Ошибок нет.
pub(super) async fn close(core: &Core, x: &Lost, found: Found, told: &mut Told) {
    let unit = super::super::unit(core, &x.deal, x.spot());
    let coin = x.clue.coins.as_ref().map(|c| c.0.clone()).or_else(|| trace::coin(core, x).ok());
    if let (Found::Credited(_), Some(coin)) = (&found, &coin) {
        crate::core::transfer_watch::release(core, coin, &x.to, &x.relay).await;
    }
    let whole = coin.map_or(x.qty, |c| crate::core::transfers::floored(core, &x.from, &c, x.part));
    let piece = if x.qty >= whole { x.part } else { x.qty };
    let spot = x.spot();
    let credited = matches!(found, Found::Credited(_));
    told.caught_up.extend(late::ended(core, &x.relay, credited));
    let apply = |d: &mut Deal| {
        if !unsolved(d, x) {
            return (None, None);
        }
        let r = match found {
            Found::Credited(r) => r,
            Found::Back(why) => {
                d.usdt_accepted.retain(|a| a.relay != x.relay);
                let why = format!("вывод {} не ушёл: {why}", x.relay);
                return (None, Some(failed(d, (&spot, x.part), Why::unsent(&why), unit)));
            }
            Found::Unknown(why) => {
                d.usdt_accepted.iter_mut().filter(|a| a.relay == x.relay).for_each(|a| a.checking = false);
                let why = format!("после перезапуска не доказано, что вывод дошёл ({why}) — {CHECK}");
                return (None, Some(failed(d, (&spot, x.part), Why::maybe(&why), unit)));
            }
        };
        d.usdt_accepted.retain(|a| a.relay != x.relay);
        let line = format!("{} {} → {}, зачислено {} {unit}", x.deal, h::venue(&x.from.0), h::venue(&x.to.0), r.credited);
        d.note(format!("USDT вернулись (выяснено после перезапуска, вывод {}): зачислено {} {unit}{}", x.relay, r.credited, r.tail(&unit)));
        // Кусок общего возврата группы (cash_return_pieces.rs): остаток не отправлялся — его решает человек.
        let kept = d.group.is_some().then(|| pieces::of(d, &spot).map_or(Decimal::ZERO, |p| p.amount));
        if let Some(done) = kept.filter(|_| x.relay.strip_prefix(&x.deal).is_some_and(|s| s.contains("up"))) {
            let rest = pieces::ok(d, (&spot, &x.to), done + x.part, piece, &r);
            let why = "общий возврат группы прерван перезапуском; остаток не отправлен";
            let bad = (!rest.is_zero()).then(|| failed(d, (&spot, rest), Why::unsent(why), unit));
            return (Some(line), bad);
        }
        // Решение 770: дома нужна другая валюта — пришедшее меняется (cash_return_came.rs).
        if !came::arrived(d, (&spot, &x.to), x.part, &r) {
            crate::core::cash_accepted::forget_finished(d, &spot);
            put(d, r.done(x.part, &spot, x.to.clone()));
        }
        (Some(line), None)
    };
    let done = Box::pin(commit_past(core, &x.deal, x.at(), &mut told.closed, apply)).await;
    let (back, bad) = done.unwrap_or_default();
    came::swaps(core, &x.deal);
    told.back.extend(back.map(|line| (x.from.clone(), line)));
    told.bad.extend(bad);
}

/// Часть «не вернулись» — в сделку. Принимает: сделку, (место, сумму), причину, монету. Возвращает: что известить.
pub(super) fn failed(d: &mut Deal, (spot, amount): (&Spot, Decimal), why: Why, unit: String) -> Bad {
    let at = &spot.at;
    let (text, maybe) = settle(d, spot, why);
    let why = Why { text: &text, maybe };
    d.note(not_returned_text(&d.id, amount, at, why, &unit));
    put(d, why.state(amount, spot));
    Bad { deal: d.id.clone(), amount, at: at.clone(), why: text, maybe, unit }
}
