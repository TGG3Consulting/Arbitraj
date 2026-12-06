//! Файл: venues/bsc_dex/send/canonical_receipt.rs.
//! Денежный круг связывает расход/зачисление с транзакцией в каноническом блоке.
//! Повторная проверка перед POST использует тот же хеш блока, индекс и настроенную глубину.
//! Недобранная глубина своей транзакции — состояние «ждём» (Depth::Shallow), не сбой: трекер ждёт дальше
//! (send/receipt.rs find_depth, send/track.rs, send/track_l1.rs); повторная проверка перед следующим действием круга
//! требует полной глубины, как раньше.
//! Формат Ethereum Execution APIs: eth_getTransactionReceipt и eth_getBlockByNumber(false).
use super::{
    super::{ctx::Ctx, node::rpc},
    receipt::Receipt,
};
use crate::gateway::{
    errors::{ErrorCode, GatewayResult},
    settlement_proofs,
};
use alloy_primitives::{B256, U64};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Copy)]
struct Inclusion {
    chain: u64,
    tx: B256,
    number: U64,
    block: B256,
    index: usize,
}
#[derive(Deserialize)]
struct Block {
    number: U64,
    hash: B256,
    transactions: Vec<Transaction>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Transaction {
    Hash(B256),
    Object { hash: B256 },
}
impl Transaction {
    fn hash(&self) -> B256 {
        match self {
            Self::Hash(v) | Self::Object { hash: v } => *v,
        }
    }
}
impl Inclusion {
    fn from(ctx: &Ctx, tx: B256, r: &Receipt) -> Option<Self> {
        if r.transaction_hash != Some(tx)
            || r.logs.iter().any(|l| {
                l.removed
                    || l.transaction_hash.is_some_and(|h| h != tx)
                    || l.block_hash.is_some_and(|h| Some(h) != r.block_hash)
                    || l.block_number
                        .is_some_and(|n| n != r.block_number.to::<u64>())
            })
        {
            return None;
        }
        Some(Self {
            tx,
            chain: ctx.chain_id()?,
            number: r.block_number,
            block: r.block_hash?,
            index: usize::try_from(r.transaction_index?.to::<u64>()).ok()?,
        })
    }
    /// Та же позиция и глубина набрана (для тестов позиции). Ошибок нет.
    #[cfg(test)]
    fn matches(self, head: U64, depth: u64, block: &Block) -> bool {
        self.depth(head, depth, block) == Some(Depth::Ready)
    }
    /// Что делает: позиция транзакции в блоке узла и набранная глубина. Принимает: голову, нужную глубину, блок.
    /// Возвращает: Some(Ready) — та же позиция и глубина набрана; Some(Shallow) — та же позиция, глубина ещё не набрана
    /// (состояние «ждём», не сбой); None — блок другой, позиции нет или голова ниже блока. Ошибок нет.
    fn depth(self, head: U64, depth: u64, block: &Block) -> Option<Depth> {
        let have = head.to::<u64>().checked_sub(self.number.to())?;
        let same = block.number == self.number
            && block.hash == self.block
            && block
                .transactions
                .get(self.index)
                .is_some_and(|v| v.hash() == self.tx);
        if !same {
            return None;
        }
        Some(if have >= depth {
            Depth::Ready
        } else {
            Depth::Shallow { have, need: depth }
        })
    }
    /// Что делает: сверяет сеть, исходный блок и позицию; глубина — send.deposit_confirmations.
    /// Возвращает: Ready или Shallow (та же позиция, глубина не набрана). Ошибки: OutcomeUnknown — сеть, блок или
    /// позиция другие; настройка; узел.
    async fn check(self, ctx: &Ctx) -> GatewayResult<Depth> {
        let depth = ctx.int("send.deposit_confirmations")?;
        let (network, head): (U64, U64) = tokio::try_join!(
            rpc::call(ctx, "eth_chainId", json!([])),
            rpc::call(ctx, "eth_blockNumber", json!([]))
        )?;
        let block: Option<Block> =
            rpc::call(ctx, "eth_getBlockByNumber", json!([self.number, false])).await?;
        let found = (network.to::<u64>() == self.chain && ctx.chain_id() == Some(self.chain))
            .then_some(block)
            .flatten()
            .and_then(|b| self.depth(head, depth, &b));
        found.ok_or_else(|| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!(
                    "Транзакция {} не найдена в исходном блоке {} на позиции {}",
                    self.tx, self.block, self.index
                ),
            )
        })
    }
    /// Что делает: то же, что check, но недобранная глубина — ошибка (проверка включений перед следующим внешним
    /// действием круга, settlement_proofs). Ошибки: OutcomeUnknown; настройка; узел.
    async fn verify(self, ctx: &Ctx) -> GatewayResult<()> {
        match self.check(ctx).await? {
            Depth::Ready => Ok(()),
            Depth::Shallow { need, .. } => Err(ctx.err(
                ErrorCode::OutcomeUnknown,
                format!(
                    "Транзакция {} ещё не подтверждена в исходном блоке {} с глубиной {}",
                    self.tx, self.block, need
                ),
            )),
        }
    }
}
pub(in crate::venues::bsc_dex) async fn verify(
    ctx: &Ctx,
    hash: B256,
    r: &Receipt,
) -> GatewayResult<()> {
    Inclusion::from(ctx, hash, r)
        .ok_or_else(|| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                "Нет привязки квитанции к позиции в блоке",
            )
        })?
        .verify(ctx)
        .await
}
/// Что делает: как observe_depth, но недобранная глубина — ошибка (восстановление исхода: fermi/recovery.rs,
/// pancakex/result.rs — исход берётся только с набранной глубиной). Ошибки: OutcomeUnknown; настройка; узел.
pub async fn observe(ctx: &Ctx, tx: B256, r: &Receipt) -> GatewayResult<()> {
    match observe_depth(ctx, tx, r).await? {
        Depth::Ready => Ok(()),
        Depth::Shallow { have, need } => Err(ctx.err(
            ErrorCode::OutcomeUnknown,
            format!("Транзакция {tx} ещё не подтверждена: глубина {have} из {need}"),
        )),
    }
}

/// Глубина своей транзакции в денежном круге (send.deposit_confirmations).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// Глубина набрана (или круг не активен — глубина не требуется).
    Ready,
    /// Транзакция в исходном блоке на своей позиции, но блоков после неё меньше нужного: ждём, это не сбой.
    Shallow { have: u64, need: u64 },
}

/// Что делает: в денежном круге (settlement_proofs активен) сверяет квитанцию с каноническим блоком; глубина набрана —
/// включение запоминается для повторной проверки перед следующим внешним действием круга.
/// Принимает: контекст, хеш, квитанцию. Возвращает: Ready (вне круга — всегда) или Shallow — ждём глубину (включение не
/// запомнено, следующий опрос проверит снова). Ошибки: OutcomeUnknown — нет привязки к блоку и индексу, блок или
/// позиция другие; настройка; узел.
pub async fn observe_depth(ctx: &Ctx, tx: B256, r: &Receipt) -> GatewayResult<Depth> {
    if !settlement_proofs::active() {
        return Ok(Depth::Ready);
    }
    let inclusion=Inclusion::from(ctx,tx,r).ok_or_else(||ctx.err(ErrorCode::OutcomeUnknown,format!("У квитанции {tx} отсутствует однозначная привязка к хешу блока и индексу транзакции")))?;
    let depth = inclusion.check(ctx).await?;
    if depth != Depth::Ready {
        return Ok(depth);
    }
    let owner = ctx.clone();
    settlement_proofs::record(
        &ctx.venue(),
        &tx.to_string(),
        inclusion.block.to_string(),
        move || {
            let owner = owner.clone();
            Box::pin(async move { inclusion.verify(&owner).await })
        },
    )?;
    Ok(Depth::Ready)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replaced_same_height_and_changed_position_reject_both_rpc_shapes() {
        let rows: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../../tests/data/hashflow_direct_2026-11-26/swaps.json"
        ))
        .unwrap();
        for row in rows {
            let mut raw = row["receipt"].clone();
            raw["transactionHash"] = row["transaction_hash"].clone();
            raw["blockHash"] = row["block_hash"].clone();
            let r: Receipt = serde_json::from_value(raw).unwrap();
            let tx = r.transaction_hash.unwrap();
            let index = r.transaction_index.unwrap().to::<usize>();
            let p = Inclusion {
                chain: row["chain_id"].as_u64().unwrap(),
                tx,
                index,
                number: r.block_number,
                block: r.block_hash.unwrap(),
            };
            for value in [json!(tx), json!({"hash":tx})] {
                let mut list = vec![json!(B256::ZERO); index + 1];
                list[index] = value;
                let mut b: Block = serde_json::from_value(
                    json!({"hash":p.block,"number":p.number,"transactions":list}),
                )
                .unwrap();
                let head = p.number + U64::from(2);
                assert!(p.matches(head, 2, &b));
                assert!(!p.matches(head, 3, &b));
                // Недобранная глубина на той же позиции — «ждём», не сбой.
                assert_eq!(
                    p.depth(head, 3, &b),
                    Some(Depth::Shallow { have: 2, need: 3 })
                );
                b.hash = B256::ZERO;
                assert!(!p.matches(head, 2, &b));
                b.hash = p.block;
                b.transactions[index] = Transaction::Hash(B256::ZERO);
                assert!(!p.matches(head, 2, &b));
            }
        }
    }
}
