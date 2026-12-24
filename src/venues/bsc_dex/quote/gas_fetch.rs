//! Файл: venues/bsc_dex/quote/gas_fetch.rs
//! Что делает: чтение цены газа с узла в кэш GasPrice (вынесено из quote/gas.rs — тело прежнее); решение 630 — чтение,
//! начатое расчётом, брошенный расчёт не прерывает (node/kept_read.rs): оно держит замок flight до записи в кэш.
//! Кто вызывает: quote/gas.rs (base).
//! От чего зависит: node/{rpc, arb_min_gas, op_fees, kept_read}.rs, quote/gas_base.rs, send/gas_mode.rs.
//! Настройки: как у quote/gas.rs.

use std::future::Future;

use alloy_primitives::U256;
use serde_json::json;
use tokio::sync::OwnedMutexGuard;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::super::ctx::Ctx;
use super::super::super::node::op_fees::Oracle;
use super::super::super::node::{arb_min_gas, kept_read, rpc};
use super::super::super::send::gas_mode::{self, GasMode};
use super::super::gas_base;
use super::{Entry, GasPrice};

impl GasPrice {
    /// fetch, которое держит замок flight до записи в кэш, даже если расчёт брошен. Принимает: окружение, замок, (номер
    /// блока, модель, сеть, оракул). Возвращает: цену в wei. Ошибки: узел.
    pub(super) fn kept(
        &self,
        ctx: &Ctx,
        one: OwnedMutexGuard<()>,
        (block, mode, chain, oracle): (u64, GasMode, Option<u64>, Option<Oracle>),
    ) -> impl Future<Output = GatewayResult<U256>> {
        let (me, c) = (self.clone(), ctx.clone());
        kept_read::kept(ctx, async move {
            let _one = one;
            me.fetch(&c, block, mode, chain, oracle).await
        })
    }

    /// Обновляет кэш цены газа с узла: legacy — eth_gasPrice; eip1559_l1 — baseFeePerGas блока (gas_base.rs) и
    /// минимум цены газа сети (node/arb_min_gas.rs refresh, решение 436).
    /// Держится под flight — один запрос на всех. Принимает: окружение, номер блока, модель. Возвращает: цену в wei.
    /// Ошибки: узел.
    async fn fetch(
        &self,
        ctx: &Ctx,
        block: u64,
        mode: GasMode,
        chain: Option<u64>,
        oracle: Option<Oracle>,
    ) -> GatewayResult<U256> {
        let mut tariff = None;
        let p: U256 = match mode {
            GasMode::Legacy => rpc::call(ctx, "eth_gasPrice", json!([])).await?,
            GasMode::Ethereum => gas_base::fetch(ctx, block).await?,
            GasMode::OpStack => {
                let oracle = oracle.ok_or_else(|| {
                    ctx.not_set("dex.op_gas_price_oracle", "не задан GasPriceOracle Base")
                })?;
                let (price, t) =
                    tokio::try_join!(gas_base::fetch(ctx, block), oracle.tariff(ctx, block))?;
                tariff = Some(t);
                price
            }
            GasMode::Eip1559L1 => {
                // Решение 436 (Б): минимум цены газа сети (ArbGasInfo) — с узла, вместе с baseFee того же блока.
                let (p, ()) = tokio::try_join!(
                    gas_base::fetch(ctx, block),
                    arb_min_gas::refresh(ctx, block)
                )?;
                p
            }
        };
        if chain.is_some()
            && (gas_mode::read(ctx)? != mode
                || Some(ctx.int("dex.evm_chain_id")?) != chain
                || Self::oracle(ctx, mode)? != oracle)
        {
            return Err(ctx.err(
                ErrorCode::StaleData,
                "Сеть или оракул изменились при получении цены газа",
            ));
        }
        *self.cache.lock().unwrap_or_else(|x| x.into_inner()) = Some(Entry {
            chain,
            block,
            mode,
            price: p,
            tariff,
        });
        Ok(p)
    }
}
