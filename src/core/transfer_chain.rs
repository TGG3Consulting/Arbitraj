//! Файл: core/transfer_chain.rs
//! Что делает: решение 151 — перевод сделки на кошелёк DEX зачислен по приходу монеты в блокчейне (credit_chain.rs),
//! не дожидаясь, пока биржа-отправитель отдаст в API хеш и статус вывода:
//! - зачисление сразу: время в пути, снятие карантина, журнал и уведомление deal.transfer_credited (transfer_credit.rs
//!   done), перевод на торговый счёт, подтверждение статусом депозита по хешу пришедшей транзакции в фоне
//!   (credit_mismatch.rs confirm — у DEX он же снимает ожидание поступления, wallet/inflows.rs), проверка недостачи
//!   (credit_shortfall.rs); хеш пришедшей транзакции — в перевод сделки (tx_hash) и в хронологию;
//! - хеш вывода от биржи — фоном тем же опросом withdrawal_status (venue.status_poll_ms отправителя, не дольше
//!   transfer.max_time_s от начала перевода), сделку не держит: совпал — журнал; другой хеш или вывод «отклонён» —
//!   Level::Error и уведомление exec.chain_hash_mismatch; не получен за срок — Warn и то же уведомление. Сделку не трогаем.
//!
//! Решение 253 (д): комиссии вывода нет в ответе на создание (Binance — только id) — проверка недостачи
//! (credit_shortfall.rs) ждёт фактическую комиссию из статуса вывода в том же фоновом опросе; статус не получен — по
//! справочнику сетей, как раньше.
//! Кто вызывает: core/transfers.rs (send_trade).
//! От чего зависит: transfer_credit.rs, credit_mismatch.rs, credit_shortfall.rs, credit_watch.rs (norm), credit_chain.rs
//! (строка хронологии), wait.rs, deps.rs (шлюз, журнал, уведомления).
//! Настройки: venue.status_poll_ms (отправитель), transfer.max_time_s (получатель и монета).

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use tokio::sync::Notify;

use crate::core::types::{Asset, BalanceChange, Transfer, TransferStatus, VenueId};
use crate::gateway::contract::Venue;
use crate::gateway::errors::ErrorCode;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::credit_watch::{Ticket, norm};
use super::engine::Core;
use super::transfer_credit::Leg;
use super::wait::{Pacer, Unit};

/// Что известно о переводе к моменту зачисления по блокчейну.
pub struct Chain<'a> {
    pub units: Option<super::settlement_unit::UnitRatio>,
    pub deal: &'a str,
    pub from: &'a VenueId,
    pub to: &'a VenueId,
    pub asset: &'a Asset,
    /// Сеть отправителя (для проверки недостачи) и получателя (для зачисления).
    pub net_from: &'a str,
    pub net_to: String,
    /// Сумма вывода.
    pub qty: Decimal,
    /// Момент запроса вывода.
    pub started: DateTime<Utc>,
    /// Ответ биржи на запрос вывода (id вывода, комиссия).
    pub created: Transfer,
    pub gw_from: Arc<dyn Venue>,
    pub gw_to: Arc<dyn Venue>,
}

/// Зачисляет перевод по пришедшему поступлению. Принимает: ядро, перевод, поступление (credit_chain.rs), ожидание.
/// Возвращает: (вывод — ответ биржи с хешем пришедшей транзакции, зачисление, строка хронологии). Ошибок нет.
pub async fn finish(
    core: &Core,
    c: Chain<'_>,
    hit: BalanceChange,
    ticket: Option<Ticket>,
) -> (Transfer, Transfer, String) {
    let hash = hit.tx_hash.clone().unwrap_or_default();
    let leg = Leg {
        deal: c.deal,
        from: c.from,
        to: c.to,
        asset: c.asset,
        network: c.net_to.clone(),
        tx: hash.clone(),
        started: c.started,
    };
    let credited = Transfer {
        venue: c.to.clone(),
        asset: c.asset.clone(),
        network: c.net_to.clone(),
        amount: hit.delta,
        status: TransferStatus::Credited,
        venue_ref: String::new(),
        tx_hash: Some(hash.clone()),
        fee: None,
        updated_at: hit.at,
    };
    let by = format!("по блокчейну, не дожидаясь API {}", c.from.0);
    super::transfer_credit::done(core, &leg, &credited, hit.at, &by).await;
    super::transfer_credit::to_trading(core, &leg, &c.gw_to, &credited).await;
    // Для адресного ERC-20 зачисления квитанция и её подтверждения уже проверены перед finish.
    if !c.gw_to.needs_deposit_claim(c.asset) {
        // Решение 502: класс сделки — в задачу (task_local не наследуется).
        tokio::spawn(crate::gateway::urgency::inherit(super::credit_mismatch::confirm(
            core.clone(),
            super::credit_mismatch::owned(&leg),
            c.gw_to.clone(),
            ticket,
        )));
    }
    let mut sent = c.created.clone();
    sent.tx_hash = Some(hash.clone());
    sent.status = TransferStatus::Sent;
    // Решение 247, п. Ж: комиссия вывода — из ответа площадки на создание вывода. Решение 253 (д): её там нет (Binance
    // отдаёт только id) — проверка зачисления ждёт фактическую комиссию из статуса вывода (sender_hash, тот же опрос).
    let (d, f, t, a) = (c.deal, c.from, c.to, c.asset);
    let fee = c.created.fee.as_ref();
    let later = match fee {
        Some(fee_from_create)
            if c.qty - fee_from_create.amount == credited.amount
                || (c.created.status == TransferStatus::Sent
                    && c.created
                        .tx_hash
                        .as_deref()
                        .is_some_and(|h| confirmed_hash(h, &hash))) =>
        {
            super::credit_shortfall::check(
                core,
                d,
                f,
                t,
                a,
                c.net_from,
                c.qty,
                credited.amount,
                fee,
                Some(super::credit_shortfall::CreditProof {
                    accepted_id: &c.created.venue_ref,
                    sender: &c.created,
                    receiver: &credited,
                    wallet: &c.gw_to,
                }),
                c.units,
                // Решение 495: зачисление по блокчейну — только перевод сделки (transfers.rs go, chain = да).
                super::transfer_tax::Carry::Deal,
            )
            .await;
            None
        }
        _ => Some(Later {
            asset: a.clone(),
            net_from: c.net_from.to_string(),
            qty: c.qty,
            credited: credited.clone(),
            wallet: c.gw_to.clone(),
            units: c.units,
        }),
    };
    // Решение 502: класс сделки — в задачу (task_local не наследуется).
    tokio::spawn(crate::gateway::urgency::inherit(sender_hash(
        core.clone(),
        Check {
            deal: c.deal.to_string(),
            from: c.from.clone(),
            to: c.to.clone(),
            ticker: c.asset.ticker.clone(),
            coin: super::coin_key::scope_id(c.asset),
            created: c.created,
            hash: hash.clone(),
            started: c.started,
            gw: c.gw_from.clone(),
            later,
        },
    )));
    let note = super::credit_chain::note(c.from, credited.amount, &c.asset.ticker, &hash);
    (sent, credited, note)
}

/// Данные фоновой сверки хеша вывода.
struct Check {
    deal: String,
    from: VenueId,
    to: VenueId,
    ticker: String,
    /// Решение 211: id области «монета» настроек (адрес; без адреса — тикер).
    coin: String,
    created: Transfer,
    /// Хеш пришедшей транзакции.
    hash: String,
    started: DateTime<Utc>,
    gw: Arc<dyn Venue>,
    /// Решение 253 (д): проверка зачисления, отложенная до фактической комиссии из статуса вывода; None — уже сделана.
    later: Option<Later>,
}

/// Решение 253 (д): что нужно отложенной проверке зачисления (credit_shortfall.rs).
struct Later {
    units: Option<super::settlement_unit::UnitRatio>,
    asset: Asset,
    net_from: String,
    qty: Decimal,
    credited: Transfer,
    wallet: Arc<dyn Venue>,
}

/// Что делает: отложенная проверка зачисления с фактической комиссией из статуса вывода (решение 253 (д)); комиссии нет
/// (статус не получен) — как раньше, по справочнику сетей. Принимает: ядро, сверку, комиссию. Ошибок нет.
async fn shortfall(core: &Core, c: &Check, sender: Option<&Transfer>) {
    if let Some(l) = &c.later {
        let (d, f, t) = (c.deal.as_str(), &c.from, &c.to);
        super::credit_shortfall::check(
            core,
            d,
            f,
            t,
            &l.asset,
            &l.net_from,
            sender
                .filter(|_| c.gw.use_net_withdrawal_budget())
                .map_or(l.qty, |s| s.amount),
            l.credited.amount,
            sender
                .and_then(|s| s.fee.as_ref())
                .or(c.created.fee.as_ref()),
            sender.map(|s| super::credit_shortfall::CreditProof {
                accepted_id: &c.created.venue_ref,
                sender: s,
                receiver: &l.credited,
                wallet: &l.wallet,
            }),
            l.units,
            // Решение 495: только перевод сделки (зачисление по блокчейну, transfers.rs go, chain = да).
            super::transfer_tax::Carry::Deal,
        )
        .await;
    }
}

/// Пустые хеши не подтверждают транзакцию. Для непустых — та же нормализация, что у ожидания в сети.
fn confirmed_hash(sender: &str, received: &str) -> bool {
    let sender = norm(sender);
    !sender.is_empty() && sender == norm(received)
}

/// Фоном: хеш вывода от биржи и сверка с пришедшей транзакцией (опрос withdrawal_status, не дольше
/// transfer.max_time_s от начала перевода; не задана — сверки нет, журнал). Ошибок нет: итог — в журнал.
async fn sender_hash(core: Core, c: Check) {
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
                "{head}; хеш вывода от {} не сверяется — {}",
                c.from.0, e.message
            );
            deps.log(
                Level::Warn,
                "core.transfer_chain",
                Some(&c.from.0),
                text,
                None,
            )
            .await;
            shortfall(&core, &c, None).await;
            return;
        }
    };
    let spent = (Utc::now() - c.started).to_std().unwrap_or_default();
    let end = tokio::time::Instant::now() + total.saturating_sub(spent);
    let quiet = Notify::new();
    let mut pacer = Pacer::new("venue.status_poll_ms", Unit::Ms, Some(c.from.0.clone()));
    while tokio::time::Instant::now() < end {
        match c.gw.withdrawal_status_for(&c.created).await {
            Ok(t) if t.tx_hash.is_some() && t.status != TransferStatus::Pending => {
                // Решение 253 (д): фактическая комиссия вывода (у Binance — transactionFee истории выводов).
                let tx = t.tx_hash.as_deref().unwrap_or_default();
                if confirmed_hash(tx, &c.hash) {
                    shortfall(&core, &c, Some(&t)).await;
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
                    let text = format!(
                        "{head}, а {} отдала хеш вывода {tx} — другая транзакция. Сделку не трогаем, проверьте вручную",
                        c.from.0
                    );
                    report(&core, &c.from, Level::Error, text).await;
                    if c.created.fee.is_some() {
                        shortfall(&core, &c, None).await;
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
                shortfall(&core, &c, None).await;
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
    shortfall(&core, &c, None).await;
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
mod tests {
    use super::confirmed_hash;
    use serde_json::Value;

    #[test]
    fn a_different_or_empty_hash_cannot_confirm_the_deferred_withdrawal_fee() {
        let record: Value = serde_json::from_str(include_str!(
            "../../tests/data/poloniex_withdraw_alias_2026-11-23/ledger.json"
        ))
        .unwrap();
        let sender = record["sent"]["tx_hash"].as_str().unwrap();
        let credited = record["credited"]["tx_hash"].as_str().unwrap();
        assert!(confirmed_hash(sender, credited));
        assert!(!confirmed_hash(
            sender,
            record["sent"]["venue_ref"].as_str().unwrap()
        ));
        assert!(!confirmed_hash("", ""));
    }
}
