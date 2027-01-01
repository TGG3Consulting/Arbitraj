//! Файл: core/cash_transfer/clue.rs
//! Что делает: решение 613 (п. 4) — по чему бот сам найдёт перевод USDT вне сделки, если итог не записан (record.rs Open.clue):
//! принятый вывод (ID площадки), хеш транзакции или «чем найти» из ошибки с неизвестным исходом (gateway/pending.rs).
//! Пишется в файл учёта без ожидания: перевод не держит; не записалось — ищет человек, как раньше. Попытка кончилась
//! точным отказом — след снимается, чтобы после повтора бот не судил по прошлой попытке.
//! Кто вызывает: core/transfers.rs (sent, lost), cash_transfer.rs stage (hash), find.rs (keep), row.rs (known); core/ledger_load.rs (owned, own) — решение 619.
//! От чего зависит: record.rs, cash_return_state/{doubt,trace,late}.rs, op_error.rs, persist.rs, gateway/pending.rs. Настроек нет.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::core::cash_return_state::{doubt, late, trace};
use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::op_error::OpError;
use crate::core::persist;
use crate::core::types::{Asset, Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::errors::GatewayError;
use crate::gateway::own_op;
use crate::gateway::pending::PendingRef;

use super::record::KIND;

/// Монета перевода: учёта и она же у получателя.
pub type Coins<'a> = (&'a Asset, &'a Asset);

/// Глубина истории выводов (MEXC withdraw/history: «can query 90 days data at most»): старше — искать не по чему. Один срок для
/// возвратов USDT (решение 624) и монет остановленных сделок (решение 621).
pub const DEPTH_DAYS: i64 = 90;

/// Вывод старше глубины истории. Принимает: когда он ушёл. Ошибок нет.
pub fn expired(at: DateTime<Utc>) -> bool {
    (Utc::now() - at).num_days() >= DEPTH_DAYS
}

/// След перевода. Пусто — искать не по чему.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Clue {
    #[serde(default)]
    pub coins: Option<Box<(Asset, Asset)>>,
    /// Вывод, принятый отправителем.
    #[serde(default)]
    pub sent: Option<Box<Transfer>>,
    /// Исход вывода неизвестен: запрос и «чем найти».
    #[serde(default)]
    pub ask: Option<Box<(WithdrawRequest, PendingRef)>>,
    /// Хеш транзакции.
    #[serde(default)]
    pub tx: Option<String>,
}

impl PartialEq for Clue {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Clue {
    /// Ничего не записано. Ошибок нет.
    pub fn is_empty(&self) -> bool {
        self.coins.is_none() && self.sent.is_none() && self.ask.is_none() && self.tx.is_none()
    }

    /// Решение 619: после перезапуска ID принятого вывода занят, а вывод без исхода — в учёте отправленных (gateway/own_op.rs):
    /// такой же новый вывод не примет чужую запись за свою. Принимает: ID перевода. Ошибок нет.
    pub fn own(&self, id: &str) {
        if let Some(t) = self.sent.as_deref() {
            own_op::own(&t.venue, &t.venue_ref, id);
        } else if let Some((req, p)) = self.ask.as_deref()
            && let Some(key) = p.client_id.as_deref()
        {
            // Kraken округляет сумму перед отправкой — отправленная лежит в «чем найти».
            let sent = p.parse.as_ref().and_then(|x| serde_json::from_value(x.get("amount")?.clone()).ok());
            own_op::begin(&req.venue, key, &own_op::terms(req, sent.unwrap_or(req.amount)));
        }
    }

    /// Есть ли по чему искать. Ошибок нет.
    pub fn known(&self) -> bool {
        self.coins.is_some() && (self.tx.is_some() || self.sent.is_some() || self.ask.is_some())
    }
}

/// Решение 619: выводы сделки из базы — переводы монеты и возвраты USDT (Clue::own). Принимает: сделку. Ошибок нет.
pub fn owned(d: &Deal) {
    // Credited — запись о приходе у получателя, её ID — не вывод.
    d.transfers.iter().filter(|t| t.status != TransferStatus::Credited).for_each(|t| own_op::own(&t.venue, &t.venue_ref, &d.id));
    d.usdt_accepted.iter().for_each(|a| a.clue.own(&a.relay));
}

/// Меняет след записи в памяти и ставит её в очередь файла учёта; записи с этим ID нет — след возврата сделки (решение 624,
/// cash_return_state/trace.rs). Возвращает: новый след; None — нет ни того, ни другого. Ошибок нет.
pub(super) fn keep(core: &Core, id: &str, change: impl FnOnce(&mut Clue)) -> Option<Clue> {
    let mut book = lk(&core.inner.usdt_moves.open);
    let Some(x) = book.get_mut(id) else {
        drop(book);
        return trace::keep(core, id, change);
    };
    change(&mut x.clue);
    persist::save_nowait(&core.inner.deps.db, KIND, id, x);
    Some(x.clue.clone())
}

/// След принятого вывода. Ошибок нет.
pub fn of(t: &Transfer, (coin, on_to): Coins<'_>) -> Clue {
    Clue { coins: Some(Box::new((coin.clone(), on_to.clone()))), sent: Some(Box::new(t.clone())), ..Clue::default() }
}

/// Площадка приняла вывод: ход для экрана и след. Принимает: ядро, ID перевода, вывод, монеты. Ошибок нет.
pub fn sent(core: &Core, id: &str, t: &Transfer, coins: Coins<'_>) {
    super::stage(core, id, super::Stage::Sent);
    keep(core, id, |c| *c = of(t, coins));
    late::begin(core, id, coins.0);
}

/// Транзакция вывода известна. Ошибок нет.
pub(super) fn hash(core: &Core, id: &str, tx: &str) {
    crate::core::manual_own::stop_wait::hash(core, id, tx);
    keep(core, id, |c| c.tx = Some(tx.to_string()).filter(|t| !t.is_empty()));
}

/// Вывод кончился ошибкой: мог уйти — след из ошибки (хеш, «чем найти»), не ушёл — следа нет. Принимает: ядро, ID, запрос,
/// монеты, ошибку. Возвращает: ошибку ядра. Ошибок нет.
pub fn lost(core: &Core, id: &str, req: &WithdrawRequest, (coin, on_to): Coins<'_>, e: &GatewayError) -> OpError {
    let op = OpError::from(e);
    keep(core, id, |c| {
        *c = Clue::default();
        if doubt::maybe(&op) {
            c.coins = Some(Box::new((coin.clone(), on_to.clone())));
            c.ask = e.pending.as_deref().map(|p| Box::new((req.clone(), p.clone())));
            c.tx = e.tx.as_ref().map(|t| t.hash.to_string());
        }
    });
    op
}
