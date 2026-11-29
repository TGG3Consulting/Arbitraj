//! Поручение включает полные байты программы, способ оплаты, две валюты, минимум, получателя и срок.
use super::{fill, signed_call};
use crate::venues::bsc_dex::{
    pools::aqua::{self, IAqua},
    quote::v2_wallet_sim::Order,
};
use alloy::{
    rpc::types::Log,
    sol_types::{SolCall, SolEvent},
};
use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
pub(in crate::venues::bsc_dex) use aqua::IGuard;
use aqua::ISwap;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Terms {
    pub chain: u64,
    pub target: Address,
    pub engine: Address,
    pub maker: Address,
    pub hash: B256,
    pub raw: Bytes,
    pub first: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proof {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) v5: Option<Address>,
    pub terms: Terms,
    pub payer: Address,
    pub input: Address,
    pub output: Address,
    pub amount: U256,
    pub minimum: U256,
    pub deadline: U256,
}
impl Terms {
    pub(in crate::venues::bsc_dex) fn proof(
        &self,
        o: &Order,
        minimum: U256,
        deadline: U256,
    ) -> Proof {
        Proof {
            v5: None,
            terms: self.clone(),
            payer: o.payer,
            input: o.input,
            output: o.output,
            amount: o.amount,
            minimum,
            deadline,
        }
    }
}
impl Proof {
    /// Вызов цели (данные поручения). Пусто — поручение не кодируется (причина — wire); общий интерфейс данных
    /// (market_call.rs, v2_wallet_sim.rs) ждёт Bytes. Ошибок нет.
    pub fn data(&self) -> Bytes {
        self.wire().unwrap_or_default()
    }
    /// Вызов цели или причина, почему поручение не кодируется. Ошибки (текст): программа заявки не собирается из
    /// сохранённых maker / hash / raw; срок не помещается в u64 или признаки taker не собираются (прямой вызов движка).
    pub fn wire(&self) -> Result<Bytes, String> {
        let t = &self.terms;
        let order = aqua::program(t.maker, t.hash, &t.raw).ok_or_else(|| {
            format!(
                "программа заявки не собирается (maker {}, hash {})",
                t.maker, t.hash
            )
        })?;
        if self.v5.is_some() {
            return Ok(super::aqua_graph::data(self));
        }
        if t.target == t.engine {
            let deadline = u64::try_from(self.deadline)
                .map_err(|_| format!("срок {} не помещается в u64", self.deadline))?;
            let taker =
                aqua::traits(self.minimum, self.payer, deadline, t.first).ok_or_else(|| {
                    "признаки taker (минимум, плательщик, срок) не собираются".to_string()
                })?;
            return Ok(ISwap::swapCall {
                order,
                src: self.input,
                dst: self.output,
                amount: self.amount,
                taker,
            }
            .abi_encode()
            .into());
        }
        Ok(IGuard::executeCall {
            order,
            terms: IGuard::Limits {
                input: self.input,
                output: self.output,
                amount: self.amount,
                minimum: self.minimum,
                deadline: self.deadline,
                inputFirst: t.first,
            },
        }
        .abi_encode()
        .into())
    }
    pub(super) fn signed(&self) -> signed_call::Erc20Call {
        signed_call::Erc20Call {
            chain: self.terms.chain,
            payer: self.payer,
            module: self.v5.unwrap_or(self.terms.target),
            calldata: keccak256(self.data()),
        }
    }
    pub(in crate::venues::bsc_dex) fn measured(
        &self,
        logs: &[crate::venues::bsc_dex::check::simulate::SimLog],
    ) -> Option<(U256, U256)> {
        self.amounts(
            &signed_call::logs(logs)?,
            self.payer,
            self.input,
            self.output,
        )
    }
    pub(super) fn amounts(
        &self,
        logs: &[Log],
        payer: Address,
        input: Address,
        output: Address,
    ) -> Option<(U256, U256)> {
        let t = &self.terms;
        if (payer, input, output) != (self.payer, self.input, self.output) || input == output {
            return None;
        }
        let guarded = t.target != t.engine;
        let funder = self.v5.unwrap_or(payer);
        if self
            .v5
            .is_some_and(|outer| outer.is_zero() || outer == payer || !guarded)
        {
            return None;
        }
        let taker = if guarded { t.target } else { payer };
        let mut swaps = logs
            .iter()
            .filter(|l| {
                l.address() == t.engine && l.topic0() == Some(&IAqua::Swapped::SIGNATURE_HASH)
            })
            .filter_map(|l| IAqua::Swapped::decode_log_data(&l.inner.data).ok())
            .filter(|s| s.orderHash == t.hash && s.taker == taker);
        let s = swaps.next()?;
        if swaps.next().is_some()
            || (s.maker, s.tokenIn, s.tokenOut, s.amountIn) != (t.maker, input, output, self.amount)
        {
            return None;
        }
        let cash = |token, from, to| fill::moved_logs(logs, token, from, to);
        let paid = cash(input, Some(payer), None).checked_sub(cash(input, None, Some(payer)))?;
        let net = cash(output, None, Some(payer)).checked_sub(cash(output, Some(payer), None))?;
        if paid != self.amount
            || net.is_zero()
            || net < self.minimum
            || cash(
                input,
                Some(payer),
                Some(if self.v5.is_some() { funder } else { t.target }),
            ) != paid
            || (self.v5.is_some() && cash(input, Some(funder), Some(t.target)) != paid)
            || cash(output, Some(t.maker), Some(payer)) != net
        {
            return None;
        }
        if guarded {
            let mut transfers = logs.iter().filter(|l| {
                l.address() == t.target && l.topic0() == Some(&IGuard::Settled::SIGNATURE_HASH)
            });
            let f = IGuard::Settled::decode_log_data(&transfers.next()?.inner.data).ok()?;
            if transfers.next().is_some()
                || (f.orderHash, f.payer, f.recipient, f.input, f.output)
                    != (t.hash, funder, payer, input, output)
                || (f.paid, f.received, f.inputFirst) != (paid, net, t.first)
            {
                return None;
            }
        } else if net != s.amountOut {
            return None;
        }
        Some((paid, net))
    }
}
