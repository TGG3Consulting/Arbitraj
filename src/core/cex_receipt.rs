//! Зачисление Gate → Poloniex по двум приватным записям. Сигнал WS только
//! запускает чтение, завершённый депозит должен иметь хеш именно этого вывода.
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use std::sync::Arc;

use crate::core::engine::Core;
use crate::core::types::{Asset, Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::contract::{DepositSearch, Venue};

#[path = "cex_receipt_claim.rs"]
mod claim;

pub(super) enum Evidence {
    Ordinary,
    Receipt(Box<Transfer>),
}

pub(super) struct Source<'a> {
    pub core: &'a Core,
    pub request: &'a WithdrawRequest,
    pub created: &'a Transfer,
    pub sender: &'a Arc<dyn Venue>,
    pub recipient: &'a Arc<dyn Venue>,
    pub asset: &'a Asset,
    pub network: &'a str,
    pub ticket: Option<&'a crate::core::credit_watch::Ticket>,
}

/// Живёт в куче только у Gate → Poloniex, c момента отправки вывода.
pub(super) struct State {
    submitted: DateTime<Utc>,
    accounts: Option<(String, String)>,
    observed_no_hash: Option<DateTime<Utc>>,
    reported: String,
}

impl State {
    pub(super) fn capture(sender: &Arc<dyn Venue>, recipient: &Arc<dyn Venue>) -> Self {
        Self {
            submitted: Utc::now(),
            accounts: sender
                .settlement_account()
                .ok()
                .zip(recipient.settlement_account().ok()),
            observed_no_hash: None,
            reported: String::new(),
        }
    }

    pub(super) async fn inspect(
        &mut self,
        leg: &Source<'_>,
        status: &Transfer,
    ) -> Option<Evidence> {
        use crate::storage::journal::Level;
        let deal = &leg.request.deal_id;
        let id = &leg.created.venue_ref;
        let venue = leg.recipient.id();
        let has_tx = status
            .tx_hash
            .as_deref()
            .is_some_and(|h| !crate::gateway::tx_hash::norm(h).is_empty());
        let complete = status.status != TransferStatus::Pending;
        let hint = leg
            .ticket
            .and_then(crate::core::credit_watch::Ticket::unique_deposit_hint);
        if !has_tx {
            if hint.is_some() && self.observed_no_hash.is_none() {
                self.observed_no_hash = Some(Utc::now());
                leg.core
                    .inner
                    .deps
                    .log(
                        Level::Info,
                        "core.credit_proof",
                        Some(&venue.0),
                        format!("{deal}: событие депозита; Gate ещё не дал хеш вывода {id}"),
                        None,
                    )
                    .await;
            }
            return None;
        }
        if let Some(at) = self.observed_no_hash.take() {
            let ms = (Utc::now() - at).num_milliseconds();
            leg.core.inner.deps.log(Level::Info,"core.credit_proof",Some(&venue.0),
                format!("{deal}: хеш Gate по выводу {id} получен через {ms} мс после наблюдения события"),None).await;
        }
        if !complete && hint.is_none() {
            return None;
        }
        let expected = if complete {
            leg.ticket
                .and_then(crate::core::credit_watch::Ticket::expected)
        } else {
            hint
        };
        match self.check(leg, status, expected).await {
            Ok(proof) => Some(proof),
            Err(why) => {
                if why != self.reported {
                    leg.core
                        .inner
                        .deps
                        .log(
                            Level::Info,
                            "core.credit_proof",
                            Some(&venue.0),
                            format!("{deal}: {why}"),
                            None,
                        )
                        .await;
                    self.reported = why;
                }
                None
            }
        }
    }

    /// Полный ответ Gate сохраняет обычный путь. Когда одна запись этого tx уже
    /// была зачтена раньше DONE, другому выводу нужна своя запись депозита.
    async fn check(
        &self,
        leg: &Source<'_>,
        status: &Transfer,
        expected: Option<Decimal>,
    ) -> Result<Evidence, String> {
        let Source {
            core,
            request,
            created,
            sender,
            recipient,
            asset,
            network,
            ticket,
        } = *leg;
        let submitted = self.submitted;
        let accounts = self.accounts.as_ref();
        use crate::gateway::tx_hash;
        let id = &created.venue_ref;
        if id.is_empty()
            || &status.venue_ref != id
            || status.venue != request.venue
            || created.venue != request.venue
        {
            return Err("запись Gate не соответствует принятому выводу".into());
        }
        let Some(tx) = status
            .tx_hash
            .as_ref()
            .filter(|tx| !tx_hash::norm(tx).is_empty())
        else {
            return Err("Gate ещё не сообщил хеш вывода".into());
        };
        let sender_account = sender.settlement_account().map_err(|e| e.message)?;
        let owner = claim::Owner {
            sender_account,
            withdrawal: id.clone(),
            deal: request.deal_id.clone(),
        };
        let db = core.inner.deps.db.ledger();
        if status.status != TransferStatus::Pending
            && claim::accept(db, network, tx, &owner, None).await?
        {
            return Ok(Evidence::Ordinary);
        }
        let qty = expected
            .filter(|v| *v > Decimal::ZERO)
            .ok_or("точная сумма зачисления Poloniex неизвестна")?;
        if status.asset.ticker != request.asset.ticker || status.network != request.network {
            return Err("монета или сеть подтверждения Gate расходятся с заявкой".into());
        }
        let chain_tx = tx_hash::norm(tx);
        if chain_tx.len() != 64 || !chain_tx.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("хеш Gate не является 32-байтовым хешем сетевой транзакции".into());
        }
        if created.amount != request.amount
            || created.asset != request.asset
            || created.network != request.network
        {
            return Err("принятая заявка Gate не совпала с исходным запросом".into());
        }
        let recipient_account = recipient.settlement_account().map_err(|e| e.message)?;
        if !accounts.is_some_and(|(a, b)| a == &owner.sender_account && b == &recipient_account) {
            return Err("счета раннего зачисления не совпадают со счетами на момент заявки".into());
        }
        let actual_fee = status
            .fee
            .as_ref()
            .or(created.fee.as_ref())
            .ok_or("Gate ещё не подтвердил комиссию вывода")?;
        if actual_fee.asset != request.asset.ticker
            || actual_fee.amount < Decimal::ZERO
            || !(status.amount == request.amount
                || status.amount.checked_add(actual_fee.amount) == Some(request.amount))
        {
            return Err("сумма и комиссия статуса Gate не соответствуют заявке".into());
        }
        let search = DepositSearch {
            tx: tx.clone(),
            address: request.address.clone(),
            network: network.to_string(),
            expected: qty,
            started: submitted,
        };
        let candidates = recipient
            .recent_deposits(asset, &search)
            .await
            .map_err(|e| e.message)?;
        if candidates.is_empty() {
            return Err(
                "Poloniex ещё не подтвердил сетевой депозит с этим хешем, адресом, сетью и суммой"
                    .into(),
            );
        }
        if candidates.iter().any(|r| {
            r.status != TransferStatus::Credited
                || r.venue != recipient.id()
                || r.amount != qty
                || r.asset.ticker != asset.ticker
                || r.network != network
                || r.venue_ref.is_empty()
                || !r.tx_hash.as_ref().is_some_and(|h| tx_hash::same(tx, h))
        }) {
            return Err("запись Poloniex не совпала с параметрами вывода".into());
        }
        let funds = recipient
            .balance(&asset.ticker)
            .await
            .map_err(|e| e.message)?;
        if !funds
            .is_some_and(|b| b.venue == recipient.id() && b.asset == asset.ticker && b.free >= qty)
        {
            return Err("свободный торговый баланс Poloniex ещё не покрывает зачисление".into());
        }
        if recipient.settlement_account().map_err(|e| e.message)? != recipient_account
            || sender.settlement_account().map_err(|e| e.message)? != owner.sender_account
        {
            return Err("во время проверки изменились учётные данные площадки".into());
        }
        if status.status == TransferStatus::Pending
            && ticket.and_then(crate::core::credit_watch::Ticket::unique_deposit_hint) != Some(qty)
        {
            return Err("пока читалась запись, появилось конкурирующее ожидание депозита".into());
        }
        let ids = candidates.iter().map(|r| r.venue_ref.clone()).collect();
        let id = claim::choose(db, network, tx, &owner, ids).await?.ok_or(
            "проводка уже привязана к другому выводу или подходит несколько свободных записей",
        )?;
        let receipt = candidates
            .into_iter()
            .find(|r| r.venue_ref == id)
            .ok_or("привязанная запись Poloniex отсутствует")?;
        Ok(Evidence::Receipt(Box::new(receipt)))
    }
}
