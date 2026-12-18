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
//! Фоновая сверка хеша — transfer_chain_hash.rs, отложенная проверка недостачи — transfer_chain_fee.rs (решение 575:
//! перенос без изменения текста; новое — первый ответ из начатого запроса и ветка «отклонён/отменён»).
//! От чего зависит: transfer_chain_hash.rs, transfer_chain_fee.rs, transfer_credit.rs, credit_mismatch.rs, credit_shortfall.rs, credit_watch.rs (norm), credit_chain.rs
//! (строка хронологии), wait.rs, deps.rs (шлюз, журнал, уведомления).
//! Решение 524: в начале finish — запись реестра открытых выводов (chain_open.rs), сторож снимает её после сверки.
//! Настройки: venue.status_poll_ms (отправитель), transfer.max_time_s (получатель и монета).

use std::sync::Arc;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{Asset, BalanceChange, Transfer, TransferStatus, VenueId};
use crate::gateway::contract::Venue;

use super::credit_watch::Ticket;
use super::engine::Core;
use super::transfer_credit::Leg;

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

/// Зачисляет перевод по пришедшему поступлению. Принимает: ядро, перевод, поступление (credit_chain.rs), ожидание,
/// начатый запрос статуса вывода в задаче (решение 575; его ответ — первым в фоновую сверку).
/// Возвращает: (вывод — ответ биржи с хешем пришедшей транзакции, зачисление, строка хронологии). Ошибок нет.
pub async fn finish(
    core: &Core,
    c: Chain<'_>,
    hit: BalanceChange,
    ticket: Option<Ticket>,
    handed: Option<super::transfer_pending::Handed>,
) -> (Transfer, Transfer, String) {
    // Решение 524: запись реестра открытых выводов — синхронно, без ожиданий (снимает сторож после сверки хеша).
    let open = super::chain_open::start(core, &c);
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
        tokio::spawn(crate::gateway::urgency::inherit(
            super::credit_mismatch::confirm(
                core.clone(),
                super::credit_mismatch::owned(&leg),
                c.gw_to.clone(),
                ticket,
            ),
        ));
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
                        .is_some_and(|h| super::transfer_chain_hash::confirmed_hash(h, &hash))) =>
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
        _ => Some(super::transfer_chain_fee::Later {
            asset: a.clone(),
            net_from: c.net_from.to_string(),
            qty: c.qty,
            credited: credited.clone(),
            wallet: c.gw_to.clone(),
            units: c.units,
        }),
    };
    // Решение 502: класс сделки — в задачу (task_local не наследуется).
    let check = tokio::spawn(crate::gateway::urgency::inherit(
        super::transfer_chain_hash::sender_hash(
            core.clone(),
            super::transfer_chain_hash::Check {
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
                first: handed,
            },
        ),
    ));
    // Решение 524: сторож записи — до конца сверки или срока transfer.max_time_s.
    super::chain_open::watch(core, open, check);
    let note = super::credit_chain::note(c.from, credited.amount, &c.asset.ticker, &hash);
    (sent, credited, note)
}
