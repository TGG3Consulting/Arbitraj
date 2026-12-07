//! Файл: venues/bsc_dex/pools/verify_codes.rs
//! Что делает: eth_getCode пулов пачки проверки одним пакетом JSON-RPC (node/rpc.rs batch) частями по dex.verify_batch,
//! а не по одному запросу на пул в цикле: клоны Liquidity Book (verify_lb.rs, verify_lb20.rs — шаблон клона по коду)
//! и пулы Curve crypto v1 (verify_crypto_v1.rs — прокси по коду).
//! Кто вызывает: pools/verify_lb.rs, pools/verify_lb20.rs, pools/verify_crypto_v1.rs.
//! От чего зависит: node/rpc.rs (batch, SOURCE), node/jsonrpc.rs (decode), verify_lb.rs (clone_verdict).
//! Настройки: размер части — dex.verify_batch (передаёт вызывающий как size).

use alloy_primitives::{Address, Bytes};
use serde_json::json;

use super::super::ctx::Ctx;
use super::super::node::{jsonrpc, rpc};
use super::discover::Found;
use super::verify::Verdict;

/// Что делает: коды контрактов на «latest» пакетами по `size`. Принимает: окружение, адреса, размер части (0 — одна
/// часть). Возвращает: по итогу на адрес, в том же порядке (ошибка — текст узла). Ошибок нет.
pub(super) async fn codes(ctx: &Ctx, pools: &[Address], size: usize) -> Vec<Result<Bytes, String>> {
    let mut out = Vec::with_capacity(pools.len());
    for part in pools.chunks(size.max(1)) {
        let calls: Vec<(&str, serde_json::Value)> = part
            .iter()
            .map(|p| ("eth_getCode", json!([p, "latest"])))
            .collect();
        match rpc::batch(ctx, &calls).await {
            Ok(list) => out.extend(list.into_iter().map(|r| {
                r.and_then(|raw| {
                    jsonrpc::decode::<Bytes>(&raw, rpc::SOURCE).map_err(|e| ctx.tag(e))
                })
                .map_err(|e| e.message)
            })),
            Err(e) => out.extend(part.iter().map(|_| Err(e.message.clone()))),
        }
    }
    out
}

/// Клоны LB, ждущие кода: место итога в выходном списке, найденный пул, адрес пула.
#[derive(Default)]
pub(super) struct Clones(Vec<(usize, Found, Address)>);

impl Clones {
    /// Что делает: запоминает клон; итог на месте `at` заменит settle. Принимает: место, пул, адрес. Возвращает:
    /// временный итог (Failed «код не прочитан» — останется, только если settle не вызван). Ошибок нет.
    pub(super) fn wait(&mut self, at: usize, found: Found, pool: Address) -> Verdict {
        self.0.push((at, found, pool));
        Verdict::Failed(format!("код клона LB {pool:#x} не прочитан"))
    }

    /// Что делает: читает коды всех клонов пакетом и ставит итоги на их места. Принимает: окружение, выходной список,
    /// размер части. Ошибок нет (сбой узла — Failed на месте клона).
    pub(super) async fn settle(self, ctx: &Ctx, out: &mut [Verdict], size: usize) {
        let pools: Vec<Address> = self.0.iter().map(|c| c.2).collect();
        let got = codes(ctx, &pools, size).await;
        for ((at, found, pool), code) in self.0.into_iter().zip(got) {
            if let Some(slot) = out.get_mut(at) {
                *slot = super::verify_lb::clone_verdict(ctx, found, pool, code);
            }
        }
    }
}
