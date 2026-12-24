//! Файл: core/manual_own/stop_lost.rs
//! Что делает: решение 621 — вывод монет сделки кончился «исход неизвестен» (ответ биржи потерян, перевод DEX не виден в
//! блоке): сделку останавливает исполнитель, а след вывода (хеш или «чем найти» из ошибки) остаётся, и бот ищет его сам, раз в
//! круг сверки (stop_late.rs). Нашёлся — монеты в пути, дальше как у прекращённого ожидания; отклонён — монеты на отправителе.
//! Пока вывод не найден, кнопки остановленной сделки прежние (stop_book.rs place): монеты могли и не уходить.
//! Кто вызывает: core/transfers.rs (go — вывод монеты сделки). От чего зависит: cash_transfer/clue.rs (lost), stop_book.rs,
//! stop_wait.rs (ends). Настроек нет.

use crate::core::cash_transfer::clue::{self, Clue, Coins};
use crate::core::engine::Core;
use crate::core::op_error::OpError;
use crate::core::types::{DexAccountId, VenueId, WithdrawRequest};
use crate::gateway::errors::GatewayError;

use super::stop_book::{self, Late};
use super::stop_wait::ends;

/// Ошибка вывода → ошибка ядра, у неизвестного исхода — со следом. Принимает: ядро, ID перевода, (куда, счёт DEX) — только у
/// монеты сделки, запрос, монеты, ошибку. Возвращает: ошибку ядра. Ошибок нет: искать не по чему — разбирает человек.
pub fn lost(
    core: &Core,
    id: &str,
    deal: Option<(&VenueId, Option<&DexAccountId>)>,
    req: &WithdrawRequest,
    coins: Coins<'_>,
    e: &GatewayError,
) -> OpError {
    let mut op = clue::lost(core, id, req, coins, e);
    let Some((to, acc)) = deal.filter(|_| op.outcome_unknown()) else {
        return op;
    };
    let clue = Clue {
        coins: Some(Box::new((coins.0.clone(), coins.1.clone()))),
        sent: None,
        ask: e.pending.as_deref().map(|p| Box::new((req.clone(), p.clone()))),
        tx: e.tx.as_ref().map(|t| t.hash.to_string()),
    };
    if clue.known() {
        let mut x = Late::new(id, ends(core, (&req.venue, to, acc)), clue, chrono::Utc::now());
        x.stopped = true;
        stop_book::save_nowait(core, &x);
        stop_book::watch(x);
        op.message.push_str("; бот сам ищет вывод и приход монет, найдёт — сообщит");
    }
    op
}
