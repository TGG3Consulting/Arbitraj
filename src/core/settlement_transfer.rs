//! Файл: core/settlement_transfer.rs.
//! Что делает: связывает подтверждение вывода и кредит получателя.
//! Кто вызывает: исполнитель поручения.
//! От чего зависит: шлюзы выбранной сети и привязанный кошелёк; ожидание зачисления при восстановлении —
//! settlement_credit_wait.rs.
//! Настройки: пределы вывода и маппинг кошельков.
use super::settlement_effect as effect;
use crate::core::{
    engine::Core,
    types::{DexAccountId, Transfer, TransferStatus, VenueId},
};
use crate::gateway::contract::DepositClaim;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub struct Movement {
    /// Сумма из подготовленной принятой заявки (в единицах счёта отправителя).
    #[serde(default)]
    pub debited: Option<Decimal>,
    pub sent: Transfer,
    pub credit: Transfer,
}

/// Сверка перевода круга: вывод отправителя и запись депозита получателя по хешу (каждое условие — по имени).
/// Видна крейту для тестов адаптеров на живых записях (venues/mexc/history_norm_tests.rs).
pub(crate) fn verified(
    (sender, recipient): (&super::types::Asset, &super::types::Asset),
    sent: Transfer,
    credit: Transfer,
    (from, to): (&VenueId, &VenueId),
    (from_net, network): (&str, &str),
    (budget, debited): (Decimal, Decimal),
) -> Result<Movement, String> {
    let tx = sent
        .tx_hash
        .as_deref()
        .filter(|v| !v.is_empty())
        .ok_or("У вывода конверсии нет хеша")?;
    // Живой MOEW 29.11.2026: отказ без указания условия не давал понять, что именно не совпало. Каждое условие —
    // по имени с фактическими значениями (текст ошибки — в хронологию сделки и журнал core.settlement_pending).
    let same_chain = |a: &super::types::Asset, b: &super::types::Asset| {
        a.chain.as_ref().is_none_or(|c| Some(c) == b.chain.as_ref())
            && a.contract.is_none_or(|x| Some(x) == b.contract)
    };
    let checks = [
        (
            sent.venue == *from,
            format!("отправитель {} ≠ {}", sent.venue.0, from.0),
        ),
        (
            sent.network == from_net,
            format!("сеть вывода «{}» ≠ «{from_net}»", sent.network),
        ),
        (
            !sent.venue_ref.is_empty(),
            "у вывода нет ID площадки".to_string(),
        ),
        (
            matches!(sent.status, TransferStatus::Sent | TransferStatus::Credited),
            format!("статус вывода {:?}", sent.status),
        ),
        (
            sent.asset.ticker == sender.ticker,
            format!("тикер вывода «{}» ≠ «{}»", sent.asset.ticker, sender.ticker),
        ),
        (
            same_chain(&sent.asset, sender),
            "сеть/контракт актива вывода не совпали".to_string(),
        ),
        (
            sent.amount > Decimal::ZERO && sent.amount <= debited,
            format!("сумма вывода {} при списании {debited}", sent.amount),
        ),
        (
            debited <= budget,
            format!("списание {debited} больше бюджета {budget}"),
        ),
        (
            credit.status == TransferStatus::Credited,
            format!("статус депозита {:?}", credit.status),
        ),
        (
            credit.venue == *to,
            format!("получатель {} ≠ {}", credit.venue.0, to.0),
        ),
        (
            credit.amount > Decimal::ZERO && credit.amount <= debited,
            format!("сумма депозита {} при списании {debited}", credit.amount),
        ),
        (
            credit.asset.ticker == recipient.ticker,
            format!(
                "тикер депозита «{}» ≠ «{}»",
                credit.asset.ticker, recipient.ticker
            ),
        ),
        (
            same_chain(&credit.asset, recipient),
            "сеть/контракт актива депозита не совпали".to_string(),
        ),
        (
            credit.network == network,
            format!("сеть депозита «{}» ≠ «{network}»", credit.network),
        ),
        (
            credit
                .tx_hash
                .as_deref()
                .is_some_and(|s| crate::gateway::tx_hash::same(s, tx)),
            format!("хеш депозита {:?} ≠ {tx}", credit.tx_hash),
        ),
    ];
    let failed: Vec<String> = checks
        .into_iter()
        .filter(|(ok, _)| !ok)
        .map(|(_, why)| why)
        .collect();
    if !failed.is_empty() {
        return Err(format!(
            "Нет зачисления расчётного актива по хешу вывода на указанном получателе: {}",
            failed.join("; ")
        ));
    }
    Ok(Movement {
        sent,
        credit,
        debited: Some(debited),
    })
}

/// После перезапуска сначала проверяет исход исходного вывода. Новый баланс и новый адрес депозита
/// для поиска уже принятого вывода не нужны. При ещё не подтверждённом хеше оставляет шаг открытым.
pub async fn move_asset(
    core: &Core,
    id: &str,
    m: &super::settlement_market::Market,
    wallet: &DexAccountId,
    funding: bool,
    amount: Decimal,
    gas: &mut Vec<super::deal_gas::Wasted>,
) -> Result<Movement, String> {
    move_token(core, id, (m, &m.asset), wallet, funding, amount, gas).await
}

/// Перевод только актива, закреплённого в поручении. Обратное направление проверяет собственный ввод/вывод.
pub(super) async fn move_token(
    core: &Core,
    id: &str,
    (m, token): (&super::settlement_market::Market, &super::types::Asset),
    wallet: &DexAccountId,
    from_cex: bool,
    amount: Decimal,
    gas: &mut Vec<super::deal_gas::Wasted>,
) -> Result<Movement, String> {
    current(core, id, (m, token), wallet, from_cex, amount, false, gas).await
}

/// Сохранённое зачисление сверяется с площадками по прежней заявке. При отсутствии заявки
/// только ручная сверка, поскольку вывод уже мог состояться.
pub(super) async fn recheck_cash(
    core: &Core,
    p: &super::settlement_state::Plan,
    m: &super::settlement_market::Market,
    old: &Movement,
) -> Result<(), String> {
    let debited = old
        .debited
        .ok_or("У прежнего движения отсутствует исходное списание")?;
    let fresh = current(
        core,
        &p.deal,
        (m, &m.asset),
        &p.wallet,
        p.direction.buy_on == m.dex,
        debited,
        true,
        &mut vec![],
    )
    .await?;
    if fresh.sent.venue_ref != old.sent.venue_ref
        || fresh.credit.venue_ref != old.credit.venue_ref
        || fresh.sent.tx_hash != old.sent.tx_hash
        || fresh.credit.tx_hash != old.credit.tx_hash
        || fresh.sent.amount != old.sent.amount
        || fresh.credit.amount != old.credit.amount
        || fresh.sent.fee != old.sent.fee
    {
        return Err("Изменился подтверждённый перевод или зачисление. Требуется сверка".into());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn current(
    core: &Core,
    id: &str,
    (m, token): (&super::settlement_market::Market, &super::types::Asset),
    wallet: &DexAccountId,
    from_cex: bool,
    amount: Decimal,
    read_only: bool,
    gas: &mut Vec<super::deal_gas::Wasted>,
) -> Result<Movement, String> {
    use super::transfers;
    m.ensure(core)?;
    let dex = m.dex.clone();
    let cex = &m.cex;
    let (from, to) = if from_cex { (cex, &dex) } else { (&dex, cex) };
    let from_asset = m.asset_on(core, token, from);
    let to_asset = m.asset_on(core, token, to);
    let deps = &core.inner.deps;
    let sender = deps
        .gw
        .get_as(from, Some(wallet))
        .await
        .map_err(|e| e.message)?;
    if !sender.supports_settlement_withdrawal() || id.is_empty() || amount <= Decimal::ZERO {
        return Err("Нет исполнимого вывода расчётного токена".into());
    }
    if !from_cex {
        let receiver = deps.gw.get_as(to, None).await.map_err(|e| e.message)?;
        if !receiver.supports_settlement_credit() {
            return Err("Для биржи не подтверждено прямое зачисление на торговый счёт".into());
        }
    }
    if let Some(req) = effect::previous_withdrawal(&deps.db, m, id, from, to, Some(wallet))
        .await
        .map_err(|e| e.message)?
    {
        if req.amount > amount || req.asset != *token || req.asset.ticker != from_asset.ticker {
            return Err("Ранее отправленный вывод не совпадает с бюджетом и активом этапа".into());
        }
        let created = effect::withdraw(
            &deps.db,
            (m, &from_asset),
            sender.as_ref(),
            &req,
            to,
            Some(wallet),
            None,
        )
        .await
        .map_err(|e| e.message)?;
        // Аудит 29.11.2026, Д2: отказ после принятия — деньги на месте, запись шага закрывается (close_refused).
        let refused = |why: String| {
            let db = &deps.db;
            effect::close_refused(db, (m, id), (from, to), Some(wallet), why)
        };
        let sent = match sender.withdrawal_status_for(&created).await {
            Ok(t)
                if !read_only
                    && matches!(
                        t.status,
                        TransferStatus::Rejected | TransferStatus::Cancelled
                    ) =>
            {
                let why = format!(
                    "Вывод {} отклонён площадкой после принятия ({:?})",
                    created.venue_ref, t.status
                );
                return Err(refused(why).await);
            }
            Err(e)
                if !read_only && e.code == crate::gateway::errors::ErrorCode::WithdrawRejected =>
            {
                return Err(refused(e.message).await);
            }
            other => other.map_err(|e| e.message)?,
        };
        if sent.venue_ref != created.venue_ref
            || !matches!(sent.status, TransferStatus::Sent | TransferStatus::Credited)
        {
            return Err(format!(
                "Вывод {} находится в состоянии {:?}",
                created.venue_ref, sent.status
            ));
        }
        let tx = sent
            .tx_hash
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or("Биржа ещё не сообщила хеш вывода конверсии")?;
        let recipient = deps
            .gw
            .get_as(to, Some(wallet))
            .await
            .map_err(|e| e.message)?;
        let claim = DepositClaim {
            sender: from.clone(),
            withdrawal_id: created.venue_ref.clone(),
            deal: id.into(),
            expected: sender.withdrawal_wire(&created, &sent),
        };
        let net = m.transfer_network(core, &to_asset, to)?;
        let credit = match recipient
            .deposit_status_for(&to_asset, tx, &claim, None)
            .await
        {
            Ok(c) if c.status == TransferStatus::Credited || read_only => c,
            Err(e) if read_only => return Err(e.message),
            // Восстановление после перезапуска: ещё не зачислено — ждать, как обычный перевод
            // (settlement_credit_wait.rs; уточнение Тиграна 28.11.2026).
            _ => {
                let leg = super::transfer_credit::Leg {
                    deal: id,
                    from,
                    to,
                    asset: token,
                    network: net.clone(),
                    tx: tx.to_owned(),
                    started: sent.updated_at,
                };
                let wait = super::settlement_credit_wait::wait(
                    core, &leg, &recipient, &to_asset, &claim, None,
                );
                Box::pin(wait).await
            }
        };
        crate::gateway::settlement_proofs::pin(&deps.db, &m.dex, m.evm_chain_id, tx).await?;
        return verified(
            (&from_asset, &to_asset),
            sent,
            credit,
            (from, to),
            (&req.network, &net),
            (amount, req.amount),
        );
    }
    if read_only {
        return Err("Нет исходной заявки ранее подтверждённого перевода".into());
    }
    super::executor::buy_gate(core)?;
    if !super::registry_sync::enabled(core, cex) || !super::registry_sync::enabled(core, &dex) {
        return Err("Исходная биржа или конверсии выключены".into());
    }
    m.token_network(core, token, from_cex)?;
    let balance_key = if from_cex {
        from_asset.ticker.clone()
    } else {
        m.balance_key(core, token, from)
    };
    let free = super::limits::free_now(core, from, Some(wallet), &balance_key).await?;
    if amount > free {
        return Err(format!(
            "Для вывода требуется {amount} расчётного актива, свободно {free}"
        ));
    }
    let (sent, credit) =
        transfers::send_settlement(core, id, from, to, (m, token), amount, wallet, gas)
            .await
            .map_err(|e| e.to_string())?;
    let net = m.transfer_network(core, &to_asset, to)?;
    let req = effect::previous_withdrawal(&deps.db, m, id, from, to, Some(wallet))
        .await
        .map_err(|e| e.message)?
        .ok_or("У вывода отсутствует исходная заявка")?;
    crate::gateway::settlement_proofs::pin(
        &deps.db,
        &m.dex,
        m.evm_chain_id,
        sent.tx_hash
            .as_deref()
            .ok_or("Нет хеша подтверждённого движения")?,
    )
    .await?;
    verified(
        (&from_asset, &to_asset),
        sent,
        credit,
        (from, to),
        (&req.network, &net),
        (amount, req.amount),
    )
}
