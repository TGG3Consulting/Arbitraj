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
    Receipt(Transfer),
}

/// Полный ответ Gate сохраняет обычный путь. Когда одна запись этого tx уже
/// была зачтена раньше DONE, другой заявке нужна своя уникальная запись.
/// Ошибка чтения/учёта не может быть трактована как успешный депозит.
#[allow(clippy::too_many_arguments)]
pub(super) async fn check(
    core: &Core,
    request: &WithdrawRequest,
    created: &Transfer,
    status: &Transfer,
    sender: &Arc<dyn Venue>,
    recipient: &Arc<dyn Venue>,
    asset: &Asset,
    network: &str,
    submitted: DateTime<Utc>,
    expected: Option<Decimal>,
    accounts: Option<&(String, String)>,
) -> Result<Evidence, String> {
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
    if !funds.is_some_and(|b| b.venue == recipient.id() && b.asset == asset.ticker && b.free >= qty)
    {
        return Err("свободный торговый баланс Poloniex ещё не покрывает зачисление".into());
    }
    if recipient.settlement_account().map_err(|e| e.message)? != recipient_account
        || sender.settlement_account().map_err(|e| e.message)? != owner.sender_account
    {
        return Err("во время проверки изменились учётные данные площадки".into());
    }
    let ids = candidates.iter().map(|r| r.venue_ref.clone()).collect();
    let id = claim::choose(db, network, tx, &owner, ids).await?.ok_or(
        "проводка уже привязана к другому выводу или подходит несколько свободных записей",
    )?;
    let receipt = candidates
        .into_iter()
        .find(|r| r.venue_ref == id)
        .ok_or("привязанная запись Poloniex отсутствует")?;
    Ok(Evidence::Receipt(receipt))
}
