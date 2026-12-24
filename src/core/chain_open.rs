//! Файл: core/chain_open.rs
//! Что делает: решение 524 — реестр выводов с биржи, засчитанных по блокчейну (решение 151, transfer_chain.rs finish),
//! которые биржа-отправитель ещё не закрыла в своём API. Сделка после такого засчитывания уже не «в пути» с этой
//! биржи (remain_others.rs leaving), а монеты вывода у биржи могут ещё лежать на торговом счёте (free или locked).
//! Пока запись открыта, снимок посторонних на этой бирже той же монеты не пишется (credit_base.rs, NoSnap::ChainOpen).
//! Запись снимается, когда фоновая сверка хеша (transfer_chain_hash.rs sender_hash) кончилась любым исходом
//! (условие «хеш есть и статус не Pending» — то же, что у выхода опроса transfers.rs), паникой, или по сроку
//! started + срок term (сторож); отменённый до сторожа finish снимает запись Drop'ом.
//! Ключ — (биржа, ID вывода у биржи); пустой ID — «сделка:количество». Поколение (epoch) — повторное открытие того же
//! ключа не снимается Drop'ом прежнего держателя. Хранение — только память; после перезапуска записи возвращает chain_open_load.rs (решение 618).
//! Кто вызывает: transfer_chain.rs (start, watch), chain_open_load.rs (open), remain_others.rs (on), credit_base.rs (через Others.chain_open).
//! От чего зависит: coin_account.rs (ключ монеты), coin_key.rs, trade_ops.rs, deps.rs (журнал), settings.
//! Настройки: transfer.max_time_s (меньший из сроков получателя и биржи-отправителя, term); у получателя не задана — запись не
//! ставится (предупреждение пишет sender_hash, transfer_chain_hash.rs).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::coin_key::CoinKey;
use crate::core::types::{Asset, Transfer, VenueId};
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::engine::Core;

/// Открытый вывод, как его видит снимок: сделка, ID вывода, количество, тикер, срок записи.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub deal: String,
    pub venue_ref: String,
    pub qty: Decimal,
    pub ticker: String,
    pub until: DateTime<Utc>,
}

struct Entry {
    coin: CoinKey,
    seen: Seen,
    until: tokio::time::Instant,
    epoch: u64,
}

type Map = HashMap<(VenueId, String), Entry>;
static OPEN: LazyLock<Mutex<Map>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static GEN: AtomicU64 = AtomicU64::new(1);

/// Держатель записи: Drop снимает её, только если поколение совпало.
pub struct Open {
    key: (VenueId, String),
    epoch: u64,
}

impl Drop for Open {
    fn drop(&mut self) {
        let mut m = OPEN.lock().unwrap_or_else(|p| p.into_inner());
        if m.get(&self.key).is_some_and(|e| e.epoch == self.epoch) {
            m.remove(&self.key);
        }
    }
}

/// Что делает: ID записи по выводу. Принимает: ответ биржи на вывод, сделку, количество. Возвращает: venue_ref или
/// «сделка:количество» при пустом. Ошибок нет.
pub fn ref_of(created: &Transfer, deal: &str, qty: Decimal) -> String {
    if created.venue_ref.is_empty() {
        format!("{deal}:{qty}")
    } else {
        created.venue_ref.clone()
    }
}

/// Что делает: открывает запись (перезапись того же ключа — новое поколение). Принимает: биржу-отправителя, ключ
/// монеты на её счёте, сделку, ответ на вывод, количество, тикер, срок (монотонный и календарный). Возвращает:
/// держатель. Ошибок нет.
#[allow(clippy::too_many_arguments)]
pub fn open(
    from: &VenueId,
    coin: CoinKey,
    deal: &str,
    created: &Transfer,
    qty: Decimal,
    ticker: &str,
    until: tokio::time::Instant,
    until_utc: DateTime<Utc>,
) -> Open {
    let key = (from.clone(), ref_of(created, deal, qty));
    let epoch = GEN.fetch_add(1, Ordering::Relaxed);
    let seen = Seen {
        deal: deal.to_string(),
        venue_ref: key.1.clone(),
        qty,
        ticker: ticker.to_string(),
        until: until_utc,
    };
    let e = Entry { coin, seen, until, epoch };
    OPEN.lock().unwrap_or_else(|p| p.into_inner()).insert(key.clone(), e);
    Open { key, epoch }
}

/// Что делает: открытые выводы монеты `coin` с биржи `from` (срок не истёк), кроме `skip` (свой вывод сделки,
/// решение 524 И6). Принимает: биржу, ключ монеты, ID вывода для пропуска. Возвращает: список по ID вывода. Ошибок нет.
pub fn on(from: &VenueId, coin: &CoinKey, skip: Option<&str>) -> Vec<Seen> {
    let now = tokio::time::Instant::now();
    let m = OPEN.lock().unwrap_or_else(|p| p.into_inner());
    let mut out: Vec<Seen> = m
        .iter()
        .filter(|((v, id), e)| {
            v == from && e.coin == *coin && e.until > now && Some(id.as_str()) != skip
        })
        .map(|(_, e)| e.seen.clone())
        .collect();
    drop(m);
    out.sort_by(|x, y| x.venue_ref.cmp(&y.venue_ref));
    out
}

/// Что делает: срок записи — меньший из transfer.max_time_s получателя (без него записи нет) и биржи-отправителя.
/// Решение 618: возврат на эту биржу ждёт чужой вывод не дольше её срока (credit_return_base.rs before_return) — запись с
/// более длинным сроком получателя срывала бы его. Принимает: ядро, биржу, получателя, монету. Ошибок нет.
pub(super) fn term(core: &Core, from: &VenueId, to: &VenueId, a: &Asset) -> Option<Duration> {
    let coin = super::coin_key::scope_id(a);
    let of = |v: &VenueId| {
        let at = crate::settings::read::At {
            venue: Some(&v.0),
            coin: Some(&coin),
        };
        core.inner.deps.settings.integer("transfer.max_time_s", at).ok()
    };
    let to = of(to)?;
    Some(Duration::from_secs(of(from).map_or(to, |s| s.min(to))))
}

/// Что делает: в начале finish (transfer_chain.rs) — запись вывода с биржи; синхронно, без ожиданий (путь сделки,
/// критика К1). Принимает: ядро, перевод. Возвращает: держатель или None (отправитель не биржа, срок не задан —
/// предупреждение пишет sender_hash). Ошибок нет.
pub fn start(core: &Core, c: &super::transfer_chain::Chain<'_>) -> Option<Open> {
    if super::trade_ops::kind(core, c.from) != Ok(VenueKind::Cex) {
        return None;
    }
    let total = term(core, c.from, c.to, c.asset)?;
    let spent = (Utc::now() - c.started).to_std().unwrap_or_default();
    let until = tokio::time::Instant::now() + total.saturating_sub(spent);
    let until_utc = c.started + chrono::Duration::from_std(total).ok()?;
    let key = super::coin_account::key(c.from, c.asset);
    Some(open(c.from, key, c.deal, &c.created, c.qty, &c.asset.ticker, until, until_utc))
}

/// Что делает: сторож записи — держит её до конца сверки хеша (любой исход, паника) или до срока, затем журнал
/// core.chain_open (Info). Принимает: ядро, держатель, задачу сверки. Ошибок нет.
pub fn watch(core: &Core, open: Option<Open>, h: tokio::task::JoinHandle<()>) {
    let Some(open) = open else { return };
    let until = OPEN
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&open.key)
        .map(|e| (e.until, e.seen.clone()));
    let Some((until, seen)) = until else { return };
    let c = core.clone();
    tokio::spawn(async move {
        let from = open.key.0.clone();
        let why = tokio::select! {
            _ = h => "сверка хеша вывода кончилась",
            _ = tokio::time::sleep_until(until) => "истёк срок transfer.max_time_s",
        };
        drop(open);
        let text = format!(
            "{}: вывод {} ({} {}) снят из реестра 524 — {why}",
            seen.deal, seen.venue_ref, seen.qty, seen.ticker
        );
        c.inner.deps.log(Level::Info, "core.chain_open", Some(&from.0), text, None).await;
    });
}

#[cfg(test)]
#[path = "chain_open_tests.rs"]
mod tests;
