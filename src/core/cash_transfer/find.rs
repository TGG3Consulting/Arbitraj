//! Файл: core/cash_transfer/find.rs
//! Что делает: решение 613 (п. 4) — перевод USDT вне сделки, чей итог не записан (перезапуск, обрыв, неизвестный исход), бот
//! ищет сам, раз в круг сверки, отдельной задачей (сверку не держит). Запросы — те же, что у обычного перевода:
//! 1. вывода ещё не видно — «чем найти» отправителю (resolve_withdraw);
//! 2. вывод известен — его статус у отправителя: хеш транзакции;
//! 3. хеш известен — зачисление у получателя: запись депозита биржи или приход на кошелёк DEX по квитанции.
//!
//! Зачислено — досыл на торговый счёт (как у обычного перевода), запись снята, журнал и usdt.relayed. Вывод отклонён или
//! откатился — причина в записи, снимает человек. Совпадение суммы и времени без ID и хеша — не доказательство: ждёт человека.
//! Кто вызывает: core/reconcile.rs (run). От чего зависит: record.rs, clue.rs, transfer_credit.rs (to_trading),
//! outcome_resolve.rs (definitive), шлюз. Настройки: ledger.reconcile_interval_s (круг сверки).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::core::cash_return_state::CHECK;
use crate::core::engine::{Core, lk};
use crate::core::outcome_resolve::definitive;
use crate::core::transfer_credit::{Leg, to_trading};
use crate::core::types::{DexAccountId, Transfer, TransferStatus, VenueId};
use crate::gateway::contract::{DepositClaim, Venue};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::notify::human as hu;
use crate::storage::journal::Level;

use super::clue::{Clue, keep};
use super::record::{Open, clear, stuck};
use super::row::venue;

/// Состояние поиска: идёт ли круг и последняя причина сбоя по ID (в журнал — только новая).
#[derive(Default)]
pub struct Search {
    busy: AtomicBool,
    said: Mutex<HashMap<String, String>>,
}

/// Что известно о переводе.
pub enum Found {
    Credited(Box<Transfer>),
    /// Вывода нет: отклонён или откатился.
    Back(String),
    NotYet,
}

/// Какой перевод ищем: ID перевода, концы («биржа» или «dex/кошелёк»). Общее для перевода вне сделки и возврата сделки.
pub struct Way<'a> {
    pub id: &'a str,
    pub from: &'a str,
    pub to: &'a str,
}

/// Круг поиска отдельной задачей (и монет сделок, чей перевод перестали ждать, — решение 621); прошлый ещё идёт или искать нечего — ничего. Ошибок нет.
pub fn round(core: &Core) {
    crate::core::manual_own::stop_late::round(core);
    let moves = &core.inner.usdt_moves;
    let rows: Vec<Open> =
        lk(&moves.open).values().filter(|x| x.check.is_some() && x.clue.known()).cloned().collect();
    if rows.is_empty() || moves.search.busy.swap(true, Ordering::SeqCst) {
        return;
    }
    let core = core.clone();
    tokio::spawn(async move {
        for x in rows {
            Box::pin(one(&core, &x)).await;
        }
        core.inner.usdt_moves.search.busy.store(false, Ordering::SeqCst);
    });
}

async fn one(core: &Core, x: &Open) {
    let way = Way { id: &x.id, from: &x.from, to: &x.to };
    let save = |new: &Clue| {
        keep(core, &x.id, |c| *c = new.clone());
    };
    match Box::pin(seek(core, &way, x.clue.clone(), save)).await {
        Ok(Found::NotYet) => {}
        Ok(Found::Credited(t)) => credited(core, x, &t).await,
        Ok(Found::Back(why)) => {
            keep(core, &x.id, |c| *c = Clue::default());
            stuck(core, &x.id, &format!("{why} — {CHECK}")).await;
        }
        Err(e) => {
            let new = lk(&core.inner.usdt_moves.search.said).insert(x.id.clone(), e.message.clone());
            if new.as_ref() != Some(&e.message) {
                let text = format!("Перевод USDT {}: бот ищет зачисление, пока нет: {}", x.id, e.message);
                core.inner.deps.log(Level::Info, "core.usdt_transfer", Some(&venue(&x.from).0), text, None).await;
            }
        }
    }
}

/// Адаптер конца «биржа» или «dex/кошелёк». Ошибки: площадки или кошелька нет.
pub(in crate::core) async fn end(core: &Core, key: &str) -> GatewayResult<Arc<dyn Venue>> {
    let wallet = key.split_once('/').map(|(_, w)| DexAccountId(w.to_string()));
    core.inner.deps.gw.get_as(&venue(key), wallet.as_ref()).await
}

/// Три шага поиска (см. шапку), только чтение. Принимает: ядро, перевод, след, куда записать уточнённый след (появился ID
/// вывода или хеш). Ошибки: сбой запроса — спросить позже.
pub async fn seek(core: &Core, x: &Way<'_>, mut clue: Clue, save: impl Fn(&Clue)) -> GatewayResult<Found> {
    let (from, to) = (end(core, x.from).await?, end(core, x.to).await?);
    if clue.tx.is_none() && clue.sent.is_none() && let Some(ask) = &clue.ask {
        match from.resolve_withdraw(ask.0.clone(), &ask.1).await {
            Ok(Some(t)) => {
                clue.sent = Some(Box::new(t));
                save(&clue);
            }
            Ok(None) => return Ok(Found::NotYet),
            Err(e) if definitive(&e) => return Ok(Found::Back(e.message)),
            Err(e) => return Err(e),
        }
    }
    if clue.tx.is_none() && let Some(sent) = &clue.sent {
        let t = match from.withdrawal_status_for(sent).await {
            Ok(t) if matches!(t.status, TransferStatus::Rejected | TransferStatus::Cancelled) => {
                return Ok(Found::Back(format!("вывод {} отклонён или отменён отправителем", sent.venue_ref)));
            }
            Ok(t) => t,
            Err(e) if e.code == ErrorCode::WithdrawRejected => return Ok(Found::Back(e.message)),
            Err(e) => return Err(e),
        };
        clue.tx = t.tx_hash.filter(|h| !h.is_empty() && t.status != TransferStatus::Pending);
        if clue.tx.is_some() {
            save(&clue);
        }
    }
    let (Some(tx), Some(coins)) = (&clue.tx, &clue.coins) else {
        return Ok(Found::NotYet);
    };
    match deposit(&to, x, &clue, tx).await {
        Ok(mut t) if t.status == TransferStatus::Credited => {
            t.asset = coins.0.clone();
            Ok(Found::Credited(Box::new(t)))
        }
        r if x.from.contains('/') => match from.withdrawal_status(tx).await {
            Ok(s) if s.status == TransferStatus::Rejected => Ok(Found::Back(format!("транзакция {tx} откатилась"))),
            _ => r.map(|_| Found::NotYet),
        },
        r => r.map(|_| Found::NotYet),
    }
}

/// Зачисление по хешу у получателя. Ошибки: сбой запроса, записи нет, приход этого хеша не привязать к выводу.
async fn deposit(to: &Arc<dyn Venue>, x: &Way<'_>, clue: &Clue, tx: &str) -> GatewayResult<Transfer> {
    let Some(coins) = &clue.coins else {
        return Err(GatewayError::new(ErrorCode::NotApplicable, Some(venue(x.to)), "монета перевода не записана"));
    };
    if !to.needs_deposit_claim(&coins.1) {
        return to.deposit_status(&coins.1, tx).await;
    }
    let claim = DepositClaim {
        sender: venue(x.from),
        withdrawal_id: clue.sent.as_ref().map_or_else(|| tx.to_string(), |t| t.venue_ref.clone()),
        deal: x.id.to_string(),
        expected: None,
    };
    to.deposit_status_for(&coins.1, tx, &claim, None).await
}

/// Зачислено: досыл на торговый счёт, запись снята, журнал и уведомление. Человек уже снял запись — ничего. Ошибок нет.
async fn credited(core: &Core, x: &Open, t: &Transfer) {
    if !lk(&core.inner.usdt_moves.open).contains_key(&x.id) {
        return;
    }
    let (from, to): (VenueId, VenueId) = (venue(&x.from), venue(&x.to));
    let tx = t.tx_hash.clone().unwrap_or_default();
    let leg = Leg {
        deal: &x.id,
        from: &from,
        to: &to,
        asset: &t.asset,
        network: t.network.clone(),
        tx: tx.clone(),
        started: x.at,
    };
    if let Ok(gw) = end(core, &x.to).await {
        to_trading(core, &leg, &gw, t).await;
    }
    clear(core, &x.id).await;
    lk(&core.inner.usdt_moves.search.said).remove(&x.id);
    let line = format!(
        "Перевод USDT {}: {} → {}, бот нашёл зачисление {} {} (хеш {tx}) — запись снята",
        x.id, x.from, x.to, t.amount, x.unit
    );
    let deps = &core.inner.deps;
    deps.log(Level::Info, "core.usdt_transfer", Some(&from.0), line, None).await;
    let tg = hu::Msg::new(hu::OK, "Перевод USDT нашёлся — проверять не нужно")
        .line(format!("{} {}", hu::amount(x.amount, &x.unit), hu::route(&from.0, &to.0)))
        .kv("Зачислено", hu::amount(t.amount, &x.unit))
        .id(&x.id)
        .render();
    deps.notify("usdt.relayed", Some(&from.0), &tg).await;
}
