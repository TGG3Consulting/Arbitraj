//! Confirmed KuCoin Funding staging for a rejected withdrawal of a deal's USDT proceeds.
use std::cell::RefCell;
use std::future::Future;

use rusqlite::{OptionalExtension, params};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::{Asset, Transfer, VenueId};
use crate::gateway::contract::AccountRole;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::storage::db::Db;

use super::engine::Core;
use super::op_error::OpError;
use super::usdt_hold::Held;

const KIND: &str = "kucoin_return_funding";

#[derive(Clone, Deserialize, Serialize)]
struct Receipt {
    amount: Decimal,
    order_id: String,
}

#[derive(Deserialize, Serialize)]
enum Stage {
    Ready(Receipt),
    InFlight(Option<Receipt>),
}

struct Attempt {
    funding_only: bool,
    moved: RefCell<Option<Receipt>>,
    owner: String,
    db: Db,
}

tokio::task_local! { static ATTEMPT: Attempt; }

pub(crate) fn funding_only() -> bool {
    ATTEMPT
        .try_with(|attempt| attempt.funding_only)
        .unwrap_or(false)
}

// A partial top-up does not prove ownership of funds already on MAIN.
pub(crate) async fn staged(
    moved: Decimal,
    requested: Decimal,
    order_id: Option<String>,
) -> GatewayResult<()> {
    let Some(order_id) = order_id.filter(|_| moved == requested) else {
        return Ok(());
    };
    let receipt = Receipt {
        amount: moved,
        order_id,
    };
    let Ok((db, owner)) = ATTEMPT.try_with(|attempt| {
        attempt.moved.replace(Some(receipt.clone()));
        (attempt.db.clone(), attempt.owner.clone())
    }) else {
        return Ok(());
    };
    super::persist::save(&db, KIND, &owner, &Stage::InFlight(Some(receipt)))
        .await
        .map_err(|e| {
            GatewayError::new(
                ErrorCode::OutcomeUnknown,
                None,
                format!("KuCoin Funding ledger: {e}"),
            )
        })
}

fn supported(from: &VenueId, asset: &Asset) -> bool {
    from.0 == "kucoin" && asset.ticker == "USDT"
}

async fn load(core: &Core, id: &str) -> Result<Option<Stage>, OpError> {
    let key = id.to_owned();
    let row = core
        .inner
        .deps
        .db
        .ledger()
        .read(move |db| {
            db.query_row(
                "SELECT body FROM core_state WHERE kind = ?1 AND id = ?2",
                params![KIND, key],
                |r| r.get::<_, String>(0),
            )
            .optional()
        })
        .await
        .map_err(|e| OpError::from(format!("KuCoin Funding ledger: {e}")))?;
    row.map(|body| {
        serde_json::from_str(&body)
            .map_err(|e| OpError::from(format!("KuCoin Funding ledger: {e}")))
    })
    .transpose()
}

fn blocked() -> OpError {
    OpError {
        code: Some(ErrorCode::OutcomeUnknown),
        ..OpError::from("KuCoin Funding: previous withdrawal outcome remains unresolved".to_owned())
    }
}

fn covers(staged: Decimal, funding_free: Decimal, reserved: Decimal, debit: Decimal) -> bool {
    debit > Decimal::ZERO && staged >= debit && funding_free - reserved >= debit
}

pub(super) async fn ready(
    core: &Core,
    owner: &str,
    from: &VenueId,
    asset: &Asset,
    amount: Decimal,
    others: &Held,
) -> Result<bool, OpError> {
    if !supported(from, asset) {
        return Ok(false);
    }
    let staged = match load(core, owner).await? {
        None => return Ok(false),
        Some(Stage::Ready(receipt)) => receipt.amount,
        Some(Stage::InFlight(_)) => return Err(blocked()),
    };
    let debit = super::transfers::floored(core, from, asset, amount);
    let gw = core
        .inner
        .deps
        .gw
        .get(from)
        .await
        .map_err(|e| OpError::from(&e))?;
    let accounts = gw.account_balances().await.map_err(|e| OpError::from(&e))?;
    let available = accounts
        .iter()
        .filter(|row| {
            row.error.is_none() && gw.account_role(&row.account) == AccountRole::ToTrading
        })
        .flat_map(|row| &row.balances)
        .filter(|balance| balance.asset == asset.ticker)
        .map(|balance| balance.free)
        .sum();
    if !covers(staged, available, others.amount, debit) {
        return Err(OpError::from(format!(
            "KuCoin Funding: staged {staged}, available {available}, reserved {}, need {debit}",
            others.amount,
        )));
    }
    Ok(true)
}

pub(super) async fn tracked(
    core: &Core,
    (from, asset): (&VenueId, &Asset),
    relay: &str,
    amount: Decimal,
    send: impl Future<Output = Result<(Transfer, Transfer), OpError>>,
) -> Result<(Transfer, Transfer), OpError> {
    if !supported(from, asset) {
        return send.await;
    }
    let Some(owner) = super::usdt_hold::owner_of(core, relay) else {
        return send.await;
    };
    let db = &core.inner.deps.db;
    let others = super::usdt_hold::held_except(core, from, None, Some(&owner));
    let funding = ready(core, &owner, from, asset, amount, &others).await?;
    let prior = if funding {
        let Some(Stage::Ready(staged)) = load(core, &owner).await? else {
            return Err(blocked());
        };
        Some(staged)
    } else {
        None
    };
    super::persist::save(db, KIND, &owner, &Stage::InFlight(prior.clone()))
        .await
        .map_err(|e| OpError::from(format!("KuCoin Funding ledger: {e}")))?;
    let (result, moved) = ATTEMPT
        .scope(
            Attempt {
                funding_only: funding,
                moved: RefCell::new(None),
                owner: owner.clone(),
                db: db.clone(),
            },
            async {
                let result = send.await;
                let moved = ATTEMPT.with(|attempt| attempt.moved.take());
                (result, moved)
            },
        )
        .await;
    let receipt = moved.or(prior);
    let saved = match stage_after(result.as_ref().err(), receipt) {
        Update::Remove => super::persist::remove(db, KIND, &owner).await,
        Update::Ready(receipt) => {
            super::persist::save(db, KIND, &owner, &Stage::Ready(receipt)).await
        }
        Update::KeepInFlight => Ok(()),
    };
    if let Err(e) = saved {
        core.inner
            .deps
            .log(
                crate::storage::journal::Level::Error,
                "core.usdt_return",
                Some(&from.0),
                format!("KuCoin Funding {owner}: failed to persist withdrawal state: {e}"),
                None,
            )
            .await;
    }
    result
}

enum Update {
    Remove,
    Ready(Receipt),
    KeepInFlight,
}

fn stage_after(error: Option<&OpError>, receipt: Option<Receipt>) -> Update {
    match error {
        None => Update::Remove,
        Some(e) if e.withdraw_unsent() => receipt.map_or(Update::Remove, Update::Ready),
        Some(_) => Update::KeepInFlight,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ward_only_uses_proven_funding_after_reservations() {
        let amount = Decimal::new(88_524_062_089, 8);
        assert!(covers(amount, amount, Decimal::ZERO, amount));
        assert!(!covers(amount, amount, Decimal::ONE, amount));
        assert!(!covers(Decimal::ZERO, amount, Decimal::ZERO, amount));
    }

    #[test]
    fn ward_recovers_staged_balance_only_after_a_definitive_refusal() {
        let receipt = Receipt {
            amount: Decimal::new(88_524_062_089, 8),
            order_id: "6b1300fa9b6a9b0007b5b7e4".into(),
        };
        let refusal = OpError {
            code: Some(ErrorCode::WithdrawLocked),
            ..OpError::from("KuCoin 115008".to_owned())
        };
        let Update::Ready(ready) = stage_after(Some(&refusal), Some(receipt.clone())) else {
            panic!("confirmed staging should survive the refusal");
        };
        assert_eq!(ready.amount, receipt.amount);
        assert_eq!(ready.order_id, receipt.order_id);
        assert!(matches!(
            stage_after(Some(&blocked()), Some(receipt)),
            Update::KeepInFlight
        ));
        assert!(matches!(stage_after(Some(&refusal), None), Update::Remove));
    }
}
