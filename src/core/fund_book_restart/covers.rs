//! Файл: core/fund_book_restart/covers.rs
//! Что делает: решения 577 (В15) и 633 — приход, найденный после перезапуска, перекладывается на торговый счёт, только если на счёте
//! зачисления лежат свои деньги: записи книги о прежнем переводе может не быть (не дошла до базы), и второй перевод забрал бы чужие.
//! - хватает: «свободно на счёте зачисления − своё других по книге − резерв других, который не умещается на торговом, ≥ сумма»;
//! - не хватает или баланс не прочитан — баланс мог отстать от зачисления: ещё одна проверка через ledger.reconcile_interval_s,
//!   отдельной задачей (закрытие сделки и ордера не ждут); хватило — обычный перевод;
//! - снова не хватает: на торговом за вычетом своего других и резерва сумма есть — скорее всего, это он: строка журнала; нет — запись книги
//!   «итог неизвестен» и тревога: перевода не было, переводит человек.
//!
//! Площадка ничего не перекладывает (DEX, venue.deposit_to_spot не включена) — проверять нечего. Перезапуск между двумя проверками:
//! о приходе остаётся строка журнала, второй проверки не будет (docs/TASKS.md).
//! Кто вызывает: core/transfer_credit.rs (to_trading). От чего зависит: gateway/fund_book.rs, gateway/contract.rs (account_balances,
//! account_role), cash_return_hold.rs, fund_book_alert.rs, transfer_credit.rs.
//! Настройки: venue.deposit_to_spot (площадка получателя), ledger.reconcile_interval_s (не задана — второй проверки нет).

use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use rust_decimal::Decimal;

use crate::core::cash_return_hold::Held;
use crate::core::engine::Core;
use crate::core::transfer_credit::{Leg, to_trading};
use crate::core::types::{Asset, Transfer, TransferStatus, VenueId};
use crate::gateway::contract::{AccountRole, Venue, VenueKind};
use crate::gateway::fund_book::{self, Dest, Key, Step};
use crate::settings::read::At;
use crate::storage::journal::Level;

tokio::task_local! {
    /// Идёт вторая проверка: третьей не будет.
    static SECOND: ();
}

/// Перекладывает ли площадка зачисленное на торговый счёт. Ошибок нет: настройка не задана — нет.
fn moves(core: &Core, gw: &Arc<dyn Venue>, venue: &VenueId) -> bool {
    let at = At { venue: Some(&venue.0), coin: None };
    gw.kind() == VenueKind::Cex && core.inner.deps.settings.flag("venue.deposit_to_spot", at).unwrap_or(false)
}

/// Что на счетах.
enum Seen {
    /// На счёте зачисления хватает своих денег.
    Own,
    /// Нет, но на торговом сумма есть за вычетом денег других сделок.
    Moved,
    /// Нет нигде или не прочитано — почему.
    Short(String),
}

/// Сколько резерва других сделок книга уже числит на счёте зачисления: оно вошло в `theirs`, второй раз не вычитается. Принимает:
/// ключ ноги, резерв, своё других на счёте зачисления. Ошибок нет: книга недоступна — 0 (вычитается дважды, перевода не будет).
fn booked(key: &Key, held: &Held, theirs: Decimal) -> Decimal {
    let mut deals: BTreeMap<&str, Decimal> = BTreeMap::new();
    for (id, _, sum) in &held.lines {
        *deals.entry(id).or_default() += *sum;
    }
    let on_book = |(id, sum): (&str, Decimal)| {
        // Доля сделки — разница «своё всех» и «своё всех, кроме неё».
        // Решение 770: у части с номером своя запись книги — складываются все записи сделки.
        let all = fund_book::all().unwrap_or_default().into_iter().map(|(k, _)| k.relay);
        let mine: BTreeSet<String> = all.filter(|r| r != id && crate::core::fund_book_core::owner(r).0 == id).chain([id.to_string()]).collect();
        let share = |relay: String| {
            let rest = fund_book::others(&Key { relay, ..key.clone() }, Dest::WithdrawAcc);
            rest.map_or(Decimal::ZERO, |rest| (theirs - rest).max(Decimal::ZERO))
        };
        mine.into_iter().map(share).sum::<Decimal>().min(sum)
    };
    deals.into_iter().map(on_book).sum()
}

/// Чтение счетов. Принимает: ядро, шлюз, ключ ноги, ногу, сумму. Ошибок нет: сбой — Short.
async fn look(core: &Core, gw: &Arc<dyn Venue>, key: &Key, leg: &Leg<'_>, amount: Decimal) -> Seen {
    let rows = match gw.account_balances().await {
        Ok(rows) => rows,
        Err(e) => return Seen::Short(format!("баланс счёта зачисления не прочитан: {}", e.message)),
    };
    let on = |role: AccountRole| -> Decimal {
        let rows = rows.iter().filter(|r| r.error.is_none() && gw.account_role(&r.account) == role);
        rows.flat_map(|r| &r.balances).filter(|b| b.asset == key.ticker).map(|b| b.free).sum()
    };
    let (fund, trade) = (on(AccountRole::ToTrading), on(AccountRole::Trading));
    let (theirs, busy) = match (fund_book::others(key, Dest::WithdrawAcc), fund_book::others(key, Dest::TradingAcc)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Seen::Short(e),
    };
    // Решение 770: резерв — в монете счёта; у монеты сделки его нет — 0.
    let held = crate::core::cash_return_hold::held_except(core, leg.to, None, &key.ticker, Some(leg.deal));
    let reserved = held.amount - booked(key, &held, theirs);
    // Прочая выручка других сделок ждёт на торговом; чего там не хватает — может лежать только на счёте зачисления.
    let spill = (reserved - trade).max(Decimal::ZERO);
    if fund - theirs - spill >= amount {
        return Seen::Own;
    }
    // Счёт зачисления не прочитан или площадка его не называет — «уже на торговом» не доказать.
    let read = rows.iter().any(|r| r.error.is_none() && gw.account_role(&r.account) == AccountRole::ToTrading);
    if read && trade - busy - reserved >= amount {
        return Seen::Moved;
    }
    Seen::Short(format!(
        "после перезапуска на счёте зачисления {fund} (из них других сделок {theirs}), на торговом {trade} (других сделок {busy}), \
         резерв других {reserved} — прихода {amount} не видно"
    ))
}

/// В15: можно ли переложить зачисленное. Принимает: ядро, шлюз, ногу, тикер на площадке, сумму. Возвращает: true — переводить (нога
/// начата в этом запуске — без проверки); false — не сейчас (см. шапку). Ошибок нет.
pub async fn credit_covers(core: &Core, gw: &Arc<dyn Venue>, leg: &Leg<'_>, ticker: &str, amount: Decimal) -> bool {
    if !super::resumed(core, leg.deal) || !moves(core, gw, leg.to) {
        return true;
    }
    let key = Key { relay: format!("{}:in", leg.deal), venue: leg.to.0.clone(), ticker: ticker.into() };
    let seen = look(core, gw, &key, leg, amount).await;
    let deps = &core.inner.deps;
    let step = deps.settings.integer("ledger.reconcile_interval_s", At::default()).ok();
    let wait = step.filter(|_| SECOND.try_with(|_| ()).is_err());
    let (text, why) = match (seen, wait) {
        (Seen::Own, _) => return true,
        (_, Some(s)) => {
            tokio::spawn(again(core.clone(), gw.clone(), Owned::of(leg, amount), Duration::from_secs(s)));
            (format!("{amount} {ticker} на счёте зачисления пока не видно — проверю ещё раз через {s} с"), None)
        }
        (Seen::Moved, None) => {
            let text = format!("прихода {amount} {ticker} на счёте зачисления не видно, на торговом сумма есть — если это не он, переведите вручную");
            (text, None)
        }
        (Seen::Short(why), None) => (format!("{amount} {ticker} на торговый счёт не переведено: {why}"), Some(why)),
    };
    let level = if wait.is_none() { Level::Warn } else { Level::Info };
    deps.log(level, "core.transfer_to_trading", Some(&leg.to.0), format!("{}: {text}", leg.deal), None).await;
    if let Some(why) = why {
        let _ = fund_book::set(&key, |_| Some(Step::Unknown { last: Box::new(Step::Done), why }));
        crate::core::fund_book_alert::raise(core, &key, "").await;
    }
    false
}

/// Нога и приход для второй проверки.
struct Owned {
    deal: String,
    from: VenueId,
    to: VenueId,
    asset: Asset,
    network: String,
    tx: String,
    started: chrono::DateTime<chrono::Utc>,
    amount: Decimal,
}

impl Owned {
    fn of(leg: &Leg<'_>, amount: Decimal) -> Self {
        Self {
            deal: leg.deal.to_string(),
            from: leg.from.clone(),
            to: leg.to.clone(),
            asset: leg.asset.clone(),
            network: leg.network.clone(),
            tx: leg.tx.clone(),
            started: leg.started,
            amount,
        }
    }
}

/// Вторая проверка — весь шаг «на торговый» заново: книга, счета, перевод с правилами и извещениями. Тип — в коробке: шаг зовёт
/// проверку, а она — шаг. Ошибок нет.
fn again(core: Core, gw: Arc<dyn Venue>, x: Owned, after: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        tokio::time::sleep(after).await;
        let leg = Leg {
            deal: &x.deal,
            from: &x.from,
            to: &x.to,
            asset: &x.asset,
            network: x.network.clone(),
            tx: x.tx.clone(),
            started: x.started,
        };
        let t = Transfer {
            venue: x.to.clone(),
            asset: x.asset.clone(),
            network: x.network.clone(),
            amount: x.amount,
            status: TransferStatus::Credited,
            venue_ref: String::new(),
            tx_hash: Some(x.tx.clone()),
            fee: None,
            updated_at: chrono::Utc::now(),
        };
        SECOND.scope((), to_trading(&core, &leg, &gw, &t)).await;
    })
}
