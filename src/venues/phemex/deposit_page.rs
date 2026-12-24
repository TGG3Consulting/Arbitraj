//! Файл: venues/phemex/deposit_page.rs
//! Что делает: решение 562 (Р15) — страница истории депозитов монеты одна на всех, кто ждёт её зачислений (общий
//! механизм — history_page.rs, ячейка — код монеты): запрос depositHist монеты — не больше одного на venue.status_poll_ms,
//! событие прихода монеты из потока аккаунта (депозит, не свой ордер) делает страницу устаревшей сразу.
//! Кто вызывает: deposits.rs (rows), user_stream_conn.rs (on_balance).
//! От чего зависит: history_page.rs, ctx.rs. Настройки: через history_page.rs — venue.status_poll_ms, venue.history_rows.
//! Официально: https://phemex-docs.github.io/#query-deposit-history-records (поиска по хешу нет — ищем в странице монеты).

use std::sync::Arc;

use serde_json::Value;

use crate::core::types::{BalanceChange, BalanceKind};
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::history_page;

pub use super::history_page::fresh;

/// Путь истории депозитов (Query deposit history records, #query-deposit-history-records).
pub const PATH: &str = "/phemex-deposit/wallets/api/depositHist";

/// Что делает: событие баланса потока аккаунта (#subscribe-wallet-order): приход монеты не от своего ордера
/// (Deposit, не own, больше нуля — то же, что ядро принимает как приход) — её страница устарела. Ячейки нет — ничего.
/// Принимает: изменение баланса. Ошибок нет.
pub fn on_balance(c: &BalanceChange) {
    if matches!(c.kind, BalanceKind::Deposit) && !c.own && c.delta > rust_decimal::Decimal::ZERO {
        history_page::stale(PATH, &c.asset.ticker);
    }
}

/// Что делает: записи истории депозитов монеты — общие для всех ждущих. Принимает: окружение, код монеты Phemex (как её
/// отдаёт биржа, например «1000FLOKI»). Возвращает: записи первой страницы. Ошибки: как history::fetch — общие на интервал.
pub async fn rows(ctx: &Ctx, currency: &str) -> GatewayResult<Arc<Vec<Value>>> {
    let q = vec![("currency", currency.to_string())];
    history_page::rows(ctx, PATH, currency, q).await
}
