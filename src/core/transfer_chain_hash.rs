//! Файл: core/transfer_chain_hash.rs
//! Что делает: решение 151 — фоновая сверка хеша вывода от биржи-отправителя с пришедшей транзакцией после зачисления
//! по блокчейну (опрос withdrawal_status, venue.status_poll_ms отправителя, не дольше transfer.max_time_s от начала
//! перевода): совпал — журнал; другой хеш, отказ ошибкой или статусом «отклонён/отменён» — Level::Error и уведомление
//! exec.chain_hash_mismatch; не получен за срок — Warn и то же уведомление. Сделку не трогаем.
//! Решение 516: первый ответ — от запроса, начатого в гонке (transfer_race.rs, в задаче tokio): начатый HTTP не
//! теряется и не повторяется. Перенесено из transfer_chain.rs без изменения текста, кроме этих двух мест.
//! Решение 525 (Б2): «другая транзакция» — сначала credit_cross::record (перепутанные выводы A↔B); сошлось или пара
//! ждёт хеш B — без тревоги и без проверки недостачи A (ревью Р1).
//! Кто вызывает: transfer_chain.rs (finish).
//! От чего зависит: transfer_chain_fee.rs (отложенная проверка недостачи), credit_watch.rs (norm), wait.rs, deps.rs.
//! Настройки: venue.status_poll_ms (отправитель), transfer.max_time_s (получатель и монета).

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::Notify;

use crate::core::types::{Transfer, TransferStatus, VenueId};
use crate::gateway::contract::Venue;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::credit_watch::norm;
use super::engine::Core;
use super::wait::{Pacer, Unit};

/// Данные фоновой сверки хеша вывода.
pub(super) struct Check {
    pub(super) deal: String,
    pub(super) from: VenueId,
    pub(super) to: VenueId,
    pub(super) ticker: String,
    /// Решение 211: id области «монета» настроек (адрес; без адреса — тикер).
    pub(super) coin: String,
    pub(super) created: Transfer,
    /// Хеш пришедшей транзакции.
    pub(super) hash: String,
    pub(super) started: DateTime<Utc>,
    pub(super) gw: Arc<dyn Venue>,
    /// Решение 253 (д): проверка зачисления, отложенная до фактической комиссии из статуса вывода; None — уже сделана.
    pub(super) later: Option<super::transfer_chain_fee::Later>,
    /// Решение 516: начатый запрос статуса вывода из гонки (transfer_race.rs) — его ответ первый.
    pub(super) first: Option<super::transfer_pending::Handed>,
}

/// Пустые хеши не подтверждают транзакцию. Для непустых — та же нормализация, что у ожидания в сети.
pub(super) fn confirmed_hash(sender: &str, received: &str) -> bool {
    let sender = norm(sender);
    !sender.is_empty() && sender == norm(received)
}

/// Фоном: хеш вывода от биржи и сверка с пришедшей транзакцией (опрос withdrawal_status, не дольше
/// transfer.max_time_s от начала перевода; не задана — сверки нет, журнал). Ошибок нет: итог — в журнал.
pub(super) async fn sender_hash(core: Core, mut c: Check) {
    let deps = &core.inner.deps;
    let at = At {
        venue: Some(&c.to.0),
        coin: Some(&c.coin),
    };
    let head = format!(
        "{}: {} зачислено по блокчейну (транзакция {})",
        c.deal,
        c.ticker,
        crate::notify::human::addr(&c.hash)
    );
    let total = match deps.settings.integer("transfer.max_time_s", at) {
        Ok(s) => Duration::from_secs(s),
        Err(e) => {
            let text = format!(
                "{head}; хеш вывода от {} не сверяется — {}; защита 524 не действует (снимок посторонних на {} \
                 защищён только правилом locked)",
                c.from.0, e.message, c.from.0
            );
            deps.log(
                Level::Warn,
                "core.transfer_chain",
                Some(&c.from.0),
                text,
                None,
            )
            .await;
            super::transfer_chain_fee::shortfall(&core, &c, None).await;
            return;
        }
    };
    let spent = (Utc::now() - c.started).to_std().unwrap_or_default();
    let end = tokio::time::Instant::now() + total.saturating_sub(spent);
    let quiet = Notify::new();
    let mut pacer = Pacer::new("venue.status_poll_ms", Unit::Ms, Some(c.from.0.clone()));
    while tokio::time::Instant::now() < end {
        // Решение 516: первым — ответ начатого запроса из гонки; по сроку задача отсоединяется и доводит HTTP сама.
        let r = match c.first.take() {
            Some(h) => tokio::select! {
                r = h => r.unwrap_or_else(|e| Err(GatewayError::new(
                    ErrorCode::Internal,
                    Some(c.from.clone()),
                    format!("задача ответа о выводе упала: {e}"),
                ))),
                _ = tokio::time::sleep_until(end) => break,
            },
            None => c.gw.withdrawal_status_for(&c.created).await,
        };
        match r {
            // Решение 516 (I5): отказ или отмена статусом после зачисления по блокчейну — с хешем или без — расхождение.
            Ok(t)
                if matches!(
                    t.status,
                    TransferStatus::Rejected | TransferStatus::Cancelled
                ) =>
            {
                let what = if t.status == TransferStatus::Cancelled {
                    "отменён"
                } else {
                    "отклонён"
                };
                let text = format!(
                    "{head}, а {} сообщает: вывод {what} после принятия. Сделку не трогаем, проверьте вручную",
                    c.from.0
                );
                report(&core, &c.from, Level::Error, text).await;
                super::transfer_chain_fee::shortfall(&core, &c, None).await;
                return;
            }
            Ok(t) if t.tx_hash.is_some() && t.status != TransferStatus::Pending => {
                // Решение 253 (д): фактическая комиссия вывода (у Binance — transactionFee истории выводов).
                let tx = t.tx_hash.as_deref().unwrap_or_default();
                if confirmed_hash(tx, &c.hash) {
                    super::transfer_chain_fee::shortfall(&core, &c, Some(&t)).await;
                    let text = format!("{head}; хеш вывода от {} совпал", c.from.0);
                    deps.log(
                        Level::Info,
                        "core.transfer_chain",
                        Some(&c.from.0),
                        text,
                        None,
                    )
                    .await;
                } else {
                    // Решение 525 (Б2; ревью Р1): перепутанные выводы — сошлось или пара ждёт хеш B — ни тревоги
                    // «другая транзакция», ни проверки недостачи A (итог даёт credit_cross.rs); не сошлось — тревога
                    // уже там, недостача — как раньше; допуск или срок не заданы — как до решения 525.
                    use super::credit_cross::Verdict;
                    let v =
                        super::credit_cross::record(&core, &c.deal, &c.to, &c.coin, &c.hash, tx)
                            .await;
                    if v.is_none() {
                        let text = format!(
                            "{head}, а {} отдала хеш вывода {tx} — другая транзакция. Сделку не трогаем, проверьте вручную",
                            c.from.0
                        );
                        report(&core, &c.from, Level::Error, text).await;
                    }
                    if matches!(v, None | Some(Verdict::Alarm)) && c.created.fee.is_some() {
                        super::transfer_chain_fee::shortfall(&core, &c, None).await;
                    }
                }
                return;
            }
            Err(e) if e.code == ErrorCode::WithdrawRejected => {
                let text = format!(
                    "{head}, а {} сообщает: вывод отклонён ({}). Сделку не трогаем, проверьте вручную",
                    c.from.0, e.message
                );
                report(&core, &c.from, Level::Error, text).await;
                super::transfer_chain_fee::shortfall(&core, &c, None).await;
                return;
            }
            _ => {}
        }
        tokio::select! {
            _ = pacer.pause(deps, &quiet) => {}
            _ = tokio::time::sleep_until(end) => {}
        }
    }
    let text = format!(
        "{head}; хеш вывода от {} не получен за отведённое время — проверьте вручную",
        crate::notify::human::venue(&c.from.0)
    );
    report(&core, &c.from, Level::Warn, text).await;
    super::transfer_chain_fee::shortfall(&core, &c, None).await;
}

/// Расхождение: журнал core.transfer_chain и уведомление exec.chain_hash_mismatch. Ошибок нет.
async fn report(core: &Core, from: &VenueId, level: Level, text: String) {
    let deps = &core.inner.deps;
    deps.log(level, "core.transfer_chain", Some(&from.0), &text, None)
        .await;
    let tg = crate::notify::human::from_core("exec.chain_hash_mismatch", Some(&from.0), &text);
    deps.notify("exec.chain_hash_mismatch", Some(&from.0), &tg)
        .await;
}

#[cfg(test)]
#[path = "transfer_chain_hash_tests.rs"]
mod tests;
