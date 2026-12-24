//! Файл: core/cash_return_state/restart.rs
//! Что делает: решение 624 — возврат USDT закрытой сделки, прерванный перезапуском (часть «идёт», задача потеряна с памятью):
//! 1. приход уже привязан к этому переводу (restart/claim.rs) — «вернулись» на его сумму;
//! 2. площадка вывод приняла — состояние «проверяем» (часть остаётся «идёт»: ни сам, ни кнопкой её не послать), дошёл ли он,
//!    бот выясняет фоном (search.rs), запуск не ждёт: дошёл — «вернулись», отклонён или не доказано — «не вернулись»;
//! 3. площадка вывод не подтверждала — сразу «не вернулись, мог уйти — проверьте» (решение 611).
//!
//! Новых переводов отсюда нет. Извещение — одно на все сделки круга, записи с кнопками — у каждой сделки.
//! Кто вызывает: core/ledger_load.rs. От чего зависит: search.rs, restart/claim.rs, cash_return_pieces.rs (commit, ok, failed),
//! cash_accepted.rs, transfer_watch.rs (release — карантин, поставленный этим переводом), notify. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::cash_return_parts::{all, get, put};
use crate::core::cash_return_pieces as pieces;
use crate::core::deal::Deal;
use crate::core::engine::Core;
use crate::core::types::VenueId;
use crate::gateway::urgency::{Urgency, scope};
use crate::notify::human as h;

use super::search::{Found, Lost, Rounds};
use super::{CHECK, UsdtReturn, Why, not_returned_text, settle, trace};

mod claim;
mod told;

use told::{Bad, Told};

/// Возвраты, прерванные перезапуском.
#[derive(Default)]
pub struct Batch {
    check: Vec<Lost>,
    told: Told,
}

/// Прерванные части сделки из базы (см. шапку). Принимает: ядро, сделку, куда собрать. Возвращает: true — сделка изменена
/// (сохранить). Ошибок нет.
pub fn part(core: &Core, d: &mut Deal, batch: &mut Batch) -> bool {
    let going: Vec<(Decimal, VenueId, VenueId)> = all(d)
        .into_iter()
        .filter_map(|p| match p {
            UsdtReturn::Pending { amount, from, to } => Some((*amount, from.clone(), to.clone())),
            _ => None,
        })
        .collect();
    for (amount, from, to) in &going {
        let acc = crate::core::dex_account::of(core, d).ok().flatten();
        let Some(a) = d.usdt_accepted.iter_mut().find(|a| a.from == *from && a.part == *amount) else {
            let why = format!("возврат прерван перезапуском — {CHECK}");
            let unit = crate::core::proceeds_ledger::unit_in(core, d, from);
            batch.told.bad.push(failed(d, (from, *amount), Why::maybe(&why), unit));
            continue;
        };
        let first = !std::mem::replace(&mut a.checking, true);
        let a = a.clone();
        if first {
            d.note(format!(
                "Возврат USDT прерван перезапуском: проверяем, дошёл ли вывод {} — до ответа новых переводов нет",
                a.relay
            ));
        }
        batch.check.push(Lost {
            deal: d.id.clone(),
            relay: a.relay,
            from: from.clone(),
            to: to.clone(),
            acc,
            chain: d.direction.asset.chain.clone(),
            qty: a.qty,
            part: *amount,
            clue: a.clue,
            since: d.started_at,
        });
    }
    !going.is_empty()
}

impl Batch {
    /// Запуск поиска отдельной задачей; сделки уже в учёте. Ошибок нет.
    pub fn start(self, core: &Core) {
        let (core, Batch { check, mut told }) = (core.clone(), self);
        tokio::spawn(scope(Urgency::Check, async move {
            let mut left = vec![];
            for x in check {
                match claim::credited(&core, &x).await {
                    Some(credited) => {
                        let r = crate::core::deal_return_cost::Relayed {
                            sent: x.qty,
                            credited,
                            fee_usd: None,
                            fee_note: None,
                        };
                        close(&core, &x, Found::Credited(r), &mut told).await;
                    }
                    None => left.push(x),
                }
            }
            told.send(&core).await;
            let mut rounds = Rounds::new(left);
            while let Some(list) = rounds.next(&core).await {
                let mut told = Told::default();
                for (x, found) in list {
                    close(&core, &x, found, &mut told).await;
                }
                told.send(&core).await;
            }
        }));
    }
}

/// Итог вывода — в учёт. Часть за это время изменили — ничего: второй раз не засчитывается. Ошибок нет.
async fn close(core: &Core, x: &Lost, found: Found, told: &mut Told) {
    let unit = super::unit(core, &x.deal, &x.from);
    let coin = x.clue.coins.as_ref().map(|c| c.0.clone()).or_else(|| trace::coin(core, x).ok());
    if let (Found::Credited(_), Some(coin)) = (&found, &coin) {
        crate::core::transfer_watch::release(core, coin, &x.to, &x.relay).await;
    }
    let whole = coin.map_or(x.qty, |c| crate::core::transfers::floored(core, &x.from, &c, x.part));
    let piece = if x.qty >= whole { x.part } else { x.qty };
    let way = (&x.from, &x.to);
    let apply = |d: &mut Deal| {
        let same = matches!(get(d, Some(&x.from)), Some(UsdtReturn::Pending { amount, .. }) if *amount == x.part)
            && d.usdt_accepted.iter().any(|a| a.relay == x.relay);
        if !same {
            return (None, None);
        }
        let r = match found {
            Found::Credited(r) => r,
            Found::Back(why) => {
                d.usdt_accepted.retain(|a| a.relay != x.relay);
                let why = format!("вывод {} не ушёл: {why}", x.relay);
                return (None, Some(failed(d, (&x.from, x.part), Why::unsent(&why), unit)));
            }
            Found::Unknown(why) => {
                d.usdt_accepted.iter_mut().filter(|a| a.relay == x.relay).for_each(|a| a.checking = false);
                let why = format!("после перезапуска не доказано, что вывод дошёл ({why}) — {CHECK}");
                return (None, Some(failed(d, (&x.from, x.part), Why::maybe(&why), unit)));
            }
        };
        d.usdt_accepted.retain(|a| a.relay != x.relay);
        let line = format!("{} {} → {}, зачислено {} {unit}", x.deal, h::venue(&x.from.0), h::venue(&x.to.0), r.credited);
        d.note(format!("USDT вернулись (выяснено после перезапуска, вывод {}): зачислено {} {unit}{}", x.relay, r.credited, r.tail(&unit)));
        // Кусок общего возврата группы (cash_return_pieces.rs): остаток не отправлялся — его решает человек.
        let kept = d.group.as_ref().map(|g| g.pieces.as_ref().map_or(Decimal::ZERO, |p| p.amount));
        if let Some(done) = kept.filter(|_| x.relay.strip_prefix(&x.deal).is_some_and(|s| s.contains("up"))) {
            let rest = pieces::ok(d, way, done + x.part, piece, &r);
            let why = "общий возврат группы прерван перезапуском; остаток не отправлен";
            let bad = (!rest.is_zero()).then(|| failed(d, (&x.from, rest), Why::unsent(why), unit));
            return (Some(line), bad);
        }
        crate::core::cash_accepted::forget_finished(d, &x.from);
        put(d, r.done(x.part, x.from.clone(), x.to.clone()));
        (Some(line), None)
    };
    let (back, bad) = Box::pin(pieces::commit(core, &x.deal, apply)).await.unwrap_or_default();
    told.back.extend(back.map(|line| (x.from.clone(), line)));
    told.bad.extend(bad);
}

/// Часть «не вернулись» — в сделку. Принимает: сделку, (где лежат, сумму), причину, монету. Возвращает: что известить.
fn failed(d: &mut Deal, (at, amount): (&VenueId, Decimal), why: Why, unit: String) -> Bad {
    let (text, maybe) = settle(d, at, why);
    let why = Why { text: &text, maybe };
    d.note(not_returned_text(&d.id, amount, at, why, &unit));
    put(d, why.state(amount, at));
    Bad { deal: d.id.clone(), amount, at: at.clone(), why: text, maybe, unit }
}
