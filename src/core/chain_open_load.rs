//! Файл: core/chain_open_load.rs
//! Что делает: решение 618 (К12) — реестр выводов, засчитанных по блокчейну (chain_open.rs), после перезапуска. Реестр
//! живёт в памяти, а перезапуск в середине сверки хеша терял его: монеты вывода, которые биржа ещё держит на счёте, могли
//! попасть в снимок посторонних. Восстанавливается из сделок учёта: пара «вывод с биржи → зачисление на DEX», в хронологии
//! есть строка зачисления по блокчейну с этим хешем (credit_chain.rs note), вывод моложе transfer.max_time_s. Закрыла ли
//! биржа вывод до перезапуска, по сделке не видно — запись держится до срока; цена ошибки — снимка нет чуть дольше
//! (правило B3), чужие монеты не путаются. Запросов к биржам нет.
//! Кто вызывает: core/ledger_load.rs (load, после сделок). От чего зависит: chain_open.rs, credit_chain.rs, chain.rs
//! (площадки DEX), coin_account.rs (ключ; загружен раньше сделок), settings.
//! Настройки: transfer.max_time_s (получатель и монета — та же область, что у chain_open.rs); не задана — записи нет.

use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::core::types::{Asset, Transfer, VenueId};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::chain_open::{Open, open};
use super::deal::Deal;
use super::engine::{Core, lk};

/// Вывод, который надо вернуть в реестр.
#[derive(Debug, Clone, PartialEq)]
pub struct Lost {
    pub deal: String,
    pub asset: Asset,
    pub sent: Transfer,
    pub to: VenueId,
}

/// Что делает: выводы сделки с биржи, засчитанные по блокчейну (см. шапку), без проверки срока. Принимает: сделку, признак
/// «площадка — DEX». Ошибок нет.
pub fn of(d: &Deal, dex: impl Fn(&VenueId) -> bool) -> Vec<Lost> {
    let mut out = Vec::new();
    for w in d.transfers.windows(2) {
        let (sent, got) = (&w[0], &w[1]);
        let Some(tx) = sent
            .tx_hash
            .as_ref()
            .filter(|_| sent.tx_hash == got.tx_hash)
        else {
            continue;
        };
        let note = super::credit_chain::note(&sent.venue, got.amount, &got.asset.ticker, tx);
        if dex(&sent.venue) || !dex(&got.venue) || !d.timeline.iter().any(|(_, t)| *t == note) {
            continue;
        }
        out.push(Lost {
            deal: d.id.clone(),
            asset: got.asset.clone(),
            sent: sent.clone(),
            to: got.venue.clone(),
        });
    }
    out
}

/// Что делает: возвращает записи в реестр (см. шапку); каждую держит до срока своя задача. Принимает: ядро. Возвращает:
/// сколько записей. Ошибок нет.
pub async fn restore(core: &Core) -> usize {
    let dexes = super::chain::dexes(core);
    let now = Utc::now();
    let lost: Vec<Lost> = lk(&core.inner.deals)
        .values()
        .filter(|d| !d.transfers.is_empty())
        .flat_map(|d| of(d, |v| dexes.contains(v)))
        .collect();
    let mut n = 0;
    for x in lost {
        let Some((entry, left)) = reopen(core, &x, now) else {
            continue;
        };
        n += 1;
        let text = format!(
            "{}: вывод {} ({} {}) снова в реестре 524 после перезапуска — ещё {} с",
            x.deal,
            x.sent.venue_ref,
            x.sent.amount,
            x.asset.ticker,
            left.as_secs()
        );
        let v = Some(x.sent.venue.0.as_str());
        core.inner
            .deps
            .log(Level::Info, "core.chain_open", v, text, None)
            .await;
        tokio::spawn(async move {
            tokio::time::sleep(left).await;
            drop(entry);
        });
    }
    n
}

/// Запись реестра и остаток срока. None — срок не задан или вышел. Ошибок нет.
fn reopen(core: &Core, x: &Lost, now: DateTime<Utc>) -> Option<(Open, Duration)> {
    let coin = super::coin_key::scope_id(&x.asset);
    let at = At {
        venue: Some(&x.to.0),
        coin: Some(&coin),
    };
    let max = core
        .inner
        .deps
        .settings
        .integer("transfer.max_time_s", at)
        .ok()?;
    // Время ответа биржи на вывод (transfer_chain.rs: sent — его клон) — не раньше начала перевода.
    let until = x.sent.updated_at + chrono::Duration::seconds(i64::try_from(max).ok()?);
    let left = (until - now).to_std().ok().filter(|d| !d.is_zero())?;
    let entry = open(
        &x.sent.venue,
        super::coin_account::key(&x.sent.venue, &x.asset),
        &x.deal,
        &x.sent,
        x.sent.amount,
        &x.asset.ticker,
        tokio::time::Instant::now() + left,
        until,
    );
    Some((entry, left))
}

#[cfg(test)]
#[path = "chain_open_load_tests.rs"]
mod tests;
