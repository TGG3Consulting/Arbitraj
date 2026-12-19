//! Файл: venues/bsc_dex/venue_lenders.rs
//! Что делает: решение 566, суд С-7-1 (Б2 review-7; проект §13 «кредиторы с Проверить подключение», CLAUDE.md «новое
//! подключение — с кнопкой») — метод адаптера Venue::check_lenders: «Проверить подключение» каждой строки
//! dex_dex.lenders, ТОЛЬКО чтение, без транзакций, на одном блоке узла:
//! 1) код по адресу (eth_getCode не пуст);
//! 2) вид отвечает своему вызову (view-функция, которой у контракта другого вида нет): aave_v3 — FLASHLOAN_PREMIUM_TOTAL()
//!    (Aave IPool), balancer_v2 — getProtocolFeesCollector() (Vault), balancer_v3 — getReservesOf(якорь) (Vault),
//!    uniswap_v4 — protocolFeeController() (v4-core src/interfaces/IProtocolFees.sol:51; vendored
//!    contracts/evmtest/vendor/v4-core), morpho_blue — feeRecipient() (morpho-blue src/interfaces/IMorpho.sol,
//!    IMorphoBase), pancake_infinity — getUnsettledDeltasCount() (infinity-core src/interfaces/IVault.sol:52; vendored);
//! 3) комиссия и доступно по якорю USD-монеты сети — та же книга займа, что у сделки (quote/flash_book.rs read: Aave —
//!    резерв активен, комиссия FLASHLOAN_PREMIUM_TOTAL; Balancer V2 — getFlashLoanFeePercentage; прочие — 0).
//!
//! Итог — строка на кредитора: «Подключено» с комиссией и доступным или точная причина.
//! Решение 579, этап 4: к строке добавляется, принят ли кредитор записью живой симуляции сети (exec/flash/deploy_gate.rs
//! lender_note) — займы идут только у принятых.
//! Кто вызывает: venue.rs (impl Venue — check_lenders); api/dex_universe.rs через шлюз.
//! От чего зависит: exec/flash/{mod, abi}.rs (lenders, Kind, ILenderViews), quote/flash_book.rs, node/{rpc, call}.rs,
//! tokens.rs (якорь, decimals), parts_universe.rs (токены вселенной, если она создана).
//! Настройки: dex_dex.lenders, dex.multicall3 (через call.rs), venue.quote_asset / dex.settlement_contract (якорь).

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U64, U256};
use serde_json::json;

use crate::gateway::contract::ConnectionCheck;
use crate::gateway::errors::GatewayResult;

use super::BscDex;
use super::exec::flash::abi::ILenderViews as V;
use super::exec::flash::{self, Kind, Lender};
use super::node::{call, rpc};
use super::quote::flash_book::{self, Fee, Offer};

alloy::sol! {
    /// Вызовы-признаки вида кредитора (только view).
    interface ILenderKind {
        function protocolFeeController() external view returns (address);
        function feeRecipient() external view returns (address);
        function getUnsettledDeltasCount() external view returns (uint256);
    }
}

impl BscDex {
    /// Что делает: «Проверить подключение» кредиторов (см. шапку). Возвращает: строку на кредитора по порядку настройки
    /// (не задана — одна строка с причиной). Ошибки: строка настройки не разобралась (NotConfigured), узел.
    pub(super) async fn lenders_check(&self) -> GatewayResult<Vec<ConnectionCheck>> {
        let ctx = &self.p.ctx;
        if !ctx.settings.list("dex_dex.lenders", ctx.at()).is_ok_and(|l| !l.is_empty()) {
            return Ok(vec![ConnectionCheck { ok: false, details: "dex_dex.lenders не задана — режима займа нет".into() }]);
        }
        let list = flash::lenders(ctx)?;
        let tokens = self.p.universe.get().map_or_else(|| self.p.tokens.clone(), |u| u.tokens.clone());
        let anchor = tokens.usdt(ctx).ok();
        let block: U64 = rpc::call(ctx, "eth_blockNumber", json!([])).await?;
        let at = block.to::<u64>();
        let tag = call::block_tag(at);
        let probes: Vec<(Address, Bytes)> = list.iter().map(|l| probe(l, anchor.unwrap_or_default())).collect();
        let kinds = call::try_many(ctx, &probes, &tag).await?;
        let (book, dec) = match anchor {
            Some(a) => (Some(flash_book::read(ctx, &list, a, at).await?), tokens.decimals(ctx, a).await.ok()),
            None => (None, None),
        };
        let mut out = Vec::with_capacity(list.len());
        for (i, l) in list.iter().enumerate() {
            let code: Bytes = rpc::call(ctx, "eth_getCode", json!([l.address, tag])).await?;
            let offer = book.as_ref().map(|b| b[i].1.clone());
            let mut c = verdict(l, code.is_empty(), &kinds[i], offer, dec);
            c.details += &flash::deploy_gate::lender_note(ctx, &l.label()); // Решение 579, этап 4: принят ли записью.
            out.push(c);
        }
        Ok(out)
    }
}

/// Что делает: вызов-признак вида. Принимает: кредитора, якорь (для getReservesOf Balancer V3). Ошибок нет.
fn probe(l: &Lender, anchor: Address) -> (Address, Bytes) {
    let data = match l.kind {
        Kind::AaveV3 => V::FLASHLOAN_PREMIUM_TOTALCall {}.abi_encode(),
        Kind::BalancerV2 => V::getProtocolFeesCollectorCall {}.abi_encode(),
        Kind::BalancerV3 => V::getReservesOfCall { token: anchor }.abi_encode(),
        Kind::UniswapV4 => ILenderKind::protocolFeeControllerCall {}.abi_encode(),
        Kind::MorphoBlue => ILenderKind::feeRecipientCall {}.abi_encode(),
        Kind::PancakeInfinity => ILenderKind::getUnsettledDeltasCountCall {}.abi_encode(),
    };
    (l.address, Bytes::from(data))
}

/// Что делает: ответ на вызов-признак разобрался по ABI своего вида. Ошибки: текст (откат, не тот формат).
fn kind_ok(l: &Lender, r: &Result<Bytes, String>) -> Result<(), String> {
    let b = r.as_ref().map_err(|e| e.clone())?;
    let m = |e: crate::gateway::errors::GatewayError| e.message;
    match l.kind {
        Kind::AaveV3 => call::decode::<V::FLASHLOAN_PREMIUM_TOTALCall>(b).map(|_| ()).map_err(m),
        Kind::BalancerV2 => call::decode::<V::getProtocolFeesCollectorCall>(b).map(|_| ()).map_err(m),
        Kind::BalancerV3 => call::decode::<V::getReservesOfCall>(b).map(|_| ()).map_err(m),
        Kind::UniswapV4 => call::decode::<ILenderKind::protocolFeeControllerCall>(b).map(|_| ()).map_err(m),
        Kind::MorphoBlue => call::decode::<ILenderKind::feeRecipientCall>(b).map(|_| ()).map_err(m),
        Kind::PancakeInfinity => call::decode::<ILenderKind::getUnsettledDeltasCountCall>(b).map(|_| ()).map_err(m),
    }
}

/// Что делает: итог строки кредитора. Принимает: кредитора, нет кода, ответ признака, книгу по якорю (None — якоря нет),
/// decimals якоря. Ошибок нет.
fn verdict(
    l: &Lender,
    no_code: bool,
    kind: &Result<Bytes, String>,
    offer: Option<Result<Offer, String>>,
    dec: Option<u8>,
) -> ConnectionCheck {
    let who = l.label();
    let fail = |w: String| ConnectionCheck { ok: false, details: format!("{who}: {w}") };
    if no_code {
        return fail("по адресу нет контракта (eth_getCode пуст)".into());
    }
    if let Err(e) = kind_ok(l, kind) {
        return fail(format!("контракт не отвечает как {} — проверьте вид и адрес строки ({e})", l.kind.id()));
    }
    let Some(offer) = offer else {
        return fail("код и вид верны; доступно не прочитано: не задан якорь USD-монеты сети".into());
    };
    match offer {
        Ok(o) => ConnectionCheck {
            ok: true,
            details: format!("{who}: код есть, вид отвечает, комиссия {}, доступно по якорю {}", fee_text(o.fee), units(o.available, dec)),
        },
        Err(e) => fail(format!("код и вид верны; займ по якорю недоступен: {e}")),
    }
}

/// Комиссия текстом: 0, доля в 1/10 000 или в 1e18 — в процентах. Ошибок нет.
fn fee_text(f: Fee) -> String {
    match f {
        Fee::Zero => "0 %".into(),
        Fee::Bps(p) => format!("{}.{:02} % ({p} из 10 000)", p / 100, p % 100),
        Fee::Wad(p) => format!("{p} из 1e18"),
    }
}

/// Количество в единицах токена текстом (decimals неизвестны — сырые единицы). Ошибок нет.
fn units(v: U256, dec: Option<u8>) -> String {
    let Some(d) = dec else { return format!("{v} ед.") };
    let base = U256::from(10u8).pow(U256::from(d));
    let (int, frac) = v.div_rem(base);
    let frac = format!("{:0>width$}", frac.to_string(), width = d as usize);
    let frac = frac.get(..6.min(frac.len())).unwrap_or("").trim_end_matches('0').to_string();
    if frac.is_empty() { int.to_string() } else { format!("{int}.{frac}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Текст комиссии и количества: Aave 5 из 10 000 = 0.05 %; 1,5 USDT при 18 знаках; без decimals — сырые единицы.
    #[test]
    fn fee_and_units_text() {
        assert_eq!(fee_text(Fee::Bps(5)), "0.05 % (5 из 10 000)");
        assert_eq!(fee_text(Fee::Zero), "0 %");
        let v = U256::from(15u64) * U256::from(10u64).pow(U256::from(17u64));
        assert_eq!(units(v, Some(18)), "1.5");
        assert_eq!(units(U256::from(7u64), None), "7 ед.");
        assert_eq!(units(U256::from(2_000_000u64), Some(6)), "2");
    }
}
