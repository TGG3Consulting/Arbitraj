//! Файл: venues/bsc_dex/wallet/closed_row.rs
//! Что делает: решение 627 — данные закрытой отправки в строке попыток nonce (queue_store.rs Cancels): последний целевой
//! блок бандла — до отправки, чтобы после перезапуска бот знал, когда бандл истёк; невошедшие покупки — пока их блок не
//! окончателен: при перестройке цепи старый бандл мог войти. Вторая таблица не нужна: прежние хеши nonce там уже есть
//! (Cancels.prior). У остальных отправок этих полей нет, строка та же байт в байт.
//! Кто вызывает: closed/{send, track, late, watch}.rs. От чего зависит: queue_store.rs, storage/wallet_queue.rs, persist.rs.
//! Настройки: нет.

use alloy_primitives::B256;
use serde::{Deserialize, Serialize};

use crate::core::types::{Side, TradeRequest};
use crate::gateway::pending::PendingRef;
use crate::storage::wallet_queue;

use super::super::ctx::Ctx;
use super::queue_store::{self, Cancels};

/// У скольких последних невходов строка помнит запрос и «чем найти»: глубже цепь Ethereum не перестраивают.
const ASKS: usize = 8;

/// Невошедшая закрытая транзакция.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Miss {
    pub hash: B256,
    pub nonce: u64,
    /// Последний целевой блок бандла.
    pub last: u64,
    /// Сделка (пусто — не названа).
    pub deal: String,
    /// Монета покупки: id области настроек и тикер (пусто — не покупка монеты, круг).
    pub coin: String,
    pub ticker: String,
    /// Продажа монеты сделки (решение 670).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sell: bool,
    /// Продажа сделки: запрос и «чем найти» — по ним поздний вход засчитывается сделке и после перезапуска.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Box<Ask>>,
}

/// Запрос (TradeRequest) и «чем найти» (PendingRef) — JSON, как в строке попыток.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub req: String,
    pub pend: String,
}

impl Miss {
    /// Разрешение (решение 730): обмен всегда назван сделкой (exec/restart_row.rs scope), разрешение — нет. Ошибок нет.
    pub fn approval(&self) -> bool {
        self.deal.is_empty() && self.coin.is_empty() && !self.sell
    }

    /// Запрос и «чем найти» продажи. None — не продажа сделки или запись до этого поля. Ошибок нет.
    pub fn sale(&self) -> Option<(TradeRequest, PendingRef)> {
        let a = self.ask.as_ref()?;
        Some((serde_json::from_str(&a.req).ok()?, serde_json::from_str(&a.pend).ok()?))
    }
}

/// Меняет строку попыток кошелька (писатель без ожидания коммита). Ошибок нет: итог записи — persist.rs.
fn update(ctx: &Ctx, key: &str, change: impl FnOnce(Option<Cancels>) -> Cancels + Send + 'static) {
    let next = move |old: Option<String>| {
        let old = old.and_then(|b| serde_json::from_str::<Cancels>(&b).ok());
        serde_json::to_string(&change(old)).unwrap_or_default()
    };
    wallet_queue::cancels_update(ctx.journal.db(), key, next, super::persist::done(ctx, key));
}

/// Транзакция уходит только бандлами до блока `last` включительно. Звать до отправки, после exec/restart_row.rs write.
pub fn target(ctx: &Ctx, key: &str, (nonce, hash): (u64, B256), last: u64) {
    update(ctx, key, move |old| Cancels { closed: Some(last), ..Cancels::restart(old, nonce, hash) });
}

/// Невход доказан: помнить до окончательности блока. Повтор той же записи ничего не меняет.
pub fn missed(ctx: &Ctx, key: &str, m: Miss) {
    update(ctx, key, move |old| {
        let mut row = old.unwrap_or_else(|| Cancels { nonce: m.nonce, hash: m.hash, ..Cancels::default() });
        if !row.missed.iter().any(|x| x.hash == m.hash) {
            row.missed.push(m);
            shorten(&mut row.missed);
        }
        row
    });
}

/// Строка целиком пишется несколько раз за блок, а невходов до окончательного блока — до 96. Запрос и «чем найти» (около 1,5 КБ) остаются у
/// ASKS последних и у последнего невхода каждой сделки; у прочих — хеш, nonce и блок: вошла позже — человек узнает, а память процесса
/// (gateway/closed_past.rs) помнит их все.
fn shorten(all: &mut [Miss]) {
    for i in 0..all.len().saturating_sub(ASKS) {
        let (head, tail) = all.split_at_mut(i + 1);
        if head[i].ask.is_some() && tail.iter().any(|m| m.deal == head[i].deal && m.ask.is_some()) {
            head[i].ask = None;
        }
    }
}

/// Проверка невхода кончилась.
pub fn forget(ctx: &Ctx, key: &str, hash: B256) {
    update(ctx, key, move |old| {
        let mut row = old.unwrap_or_default();
        row.missed.retain(|x| x.hash != hash);
        row
    });
}

/// Строка кошелька; не прочитана — None (вызывающий ждёт дальше, а не решает без неё).
pub async fn load(ctx: &Ctx) -> Option<Cancels> {
    queue_store::cancels_load(ctx).await.ok().flatten()
}

/// Хеши других наших транзакций того же nonce: прежние операции, их отмены и замещения.
pub async fn others(ctx: &Ctx, nonce: u64, hash: B256) -> Vec<B256> {
    let row = load(ctx).await;
    Cancels::ours(row.as_ref(), nonce).into_iter().filter(|h| *h != hash).collect()
}

/// Закрытая транзакция из строки: идущая (последний блок записан до отправки) или уже доказанный невход. Второе поле —
/// невход уже доказан. None — такой закрытой транзакции в строке нет.
pub fn find(row: &Cancels, nonce: u64, hash: B256) -> Option<(Miss, bool)> {
    if let Some(m) = row.missed.iter().find(|m| m.hash == hash) {
        return Some((m.clone(), true));
    }
    let last = row.closed.filter(|_| row.nonce == nonce && row.hash == hash)?;
    let req: Option<TradeRequest> = row.req.as_deref().and_then(|r| serde_json::from_str(r).ok());
    let deal = row.deal.clone().unwrap_or_default();
    // Круг (сторона Sell, «база → база») монету не покупает и не продаёт: стоп монеты — не о нём. Продажа сделки — exit_position.
    let sell = req.as_ref().is_some_and(|r| r.side == Side::Sell && r.exit_position);
    let asset = req.filter(|r| r.side == Side::Buy || sell).map(|r| r.asset);
    let coin = asset.as_ref().filter(|_| !sell).map(crate::core::coin_key::scope_id).unwrap_or_default();
    let ticker = asset.map(|a| a.ticker).unwrap_or_default();
    let ask = sell.then(|| Some(Box::new(Ask { req: row.req.clone()?, pend: row.pend.clone()? }))).flatten();
    Some((Miss { hash, nonce, last, deal, coin, ticker, sell, ask }, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn miss(n: u8) -> Miss {
        let (deal, coin, ticker) = ("д".into(), "0x51".into(), "DMTR".into());
        Miss { hash: B256::repeat_byte(n), nonce: 7, last: 10, deal, coin, ticker, sell: false, ask: None }
    }

    /// Строка без закрытой отправки — прежняя: новых полей в JSON нет, старая строка читается.
    #[test]
    fn other_rows_keep_their_bytes() {
        let row = Cancels::restart(None, 7, B256::repeat_byte(1));
        let text = serde_json::to_string(&row).unwrap();
        assert!(!text.contains("closed") && !text.contains("missed"), "{text}");
        assert_eq!(serde_json::from_str::<Cancels>(&text).unwrap(), row);
    }

    /// Следующая операция — с тем же nonce или с другим — невходы не теряет, а целевой блок к себе не переносит.
    #[test]
    fn misses_survive_the_next_operation() {
        let first = Cancels { closed: Some(10), missed: vec![miss(9)], ..Cancels::restart(None, 7, B256::repeat_byte(1)) };
        for nonce in [7, 8] {
            let next = Cancels::restart(Some(first.clone()), nonce, B256::repeat_byte(2));
            assert_eq!((next.closed, next.missed.len()), (None, 1), "{nonce}");
            assert_eq!(find(&next, 7, B256::repeat_byte(9)), Some((miss(9), true)));
            assert_eq!(find(&next, nonce, B256::repeat_byte(2)), None);
        }
        assert_eq!(find(&first, 7, B256::repeat_byte(1)).unwrap().0.last, 10);
    }

    /// Строка кошелька не растёт со временем продажи: «чем найти» — у последних и у последнего невхода каждой сделки.
    #[test]
    fn only_the_last_misses_keep_their_requests() {
        let ask = || Some(Box::new(Ask { req: "з".repeat(450), pend: "н".repeat(550) }));
        let mut all: Vec<Miss> = (0..96).map(|n| Miss { sell: true, ask: ask(), ..miss(n) }).collect();
        all[3].deal = "другая".into();
        shorten(&mut all);
        let kept: Vec<usize> = (0..96).filter(|i| all[*i].ask.is_some()).collect();
        assert_eq!(kept, [3, 88, 89, 90, 91, 92, 93, 94, 95]);
        let size = serde_json::to_string(&all).unwrap().len();
        assert!(size < 60_000, "{size}");
    }
}
