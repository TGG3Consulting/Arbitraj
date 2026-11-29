//! Проверка неизменяемого ERC20 моста и обеих сторон расчётного актива (профиль dex_dex.bridged_usdt — только
//! мостовой USDT). Кто вызывает: quote/cycle_cash.rs. Монета расчёта сети (dex.settlement_contract) сюда не идёт.
use super::super::ctx::Ctx;
use super::{nami, nami_batch as batch};
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    settings::cycle_cash::Profile,
};
use alloy_primitives::keccak256;
use serde_json::json;

alloy::sol! {interface IBridgedCash {
    function l1Token() external view returns(address);
    function l2Bridge() external view returns(address);
    function decimals() external view returns(uint8);
    function symbol() external view returns(string);
}}
// Standard bridged Ethereum USDT carries the same symbol and precision as its backing asset.
const USDT_SYMBOL: &str = "USDT";
const USDT_DECIMALS: u8 = 6;
/// Что делает: подтверждает мостовой USDT профиля dex_dex.bridged_usdt на финализированном блоке. Нужна только для
/// мостового USDT (решение 28.11.2026 в DECISIONS): монета расчёта сети (dex.settlement_contract, например USDC Base)
/// касса цикла без профиля — адрес из профиля сети, decimals с контракта (tokens.rs), мост не проверяется.
/// Принимает: окружение, профиль. Возвращает: decimals. Ошибки: NoRoute с названием несовпавшей проверки; узел.
pub(in crate::venues::bsc_dex) async fn verify(ctx: &Ctx, p: Profile) -> GatewayResult<u8> {
    let fail = |what: String| {
        ctx.err(
            ErrorCode::NoRoute,
            format!(
                "dex_dex.bridged_usdt: мостовой USDT {:#x} не подтверждён — {what}",
                p.token
            ),
        )
    };
    if ctx.chain_id() != Some(p.chain) {
        return Err(fail(format!(
            "сеть площадки {:?} ≠ chainId профиля {} (dex.evm_chain_id)",
            ctx.chain_id(),
            p.chain
        )));
    }
    let tag = nami::block(ctx, "finalized").await?;
    let [code, r, b, d, s] = batch::read(
        ctx,
        [
            ("eth_getCode", json!([p.token, tag])),
            batch::view(&tag, p.token, IBridgedCash::l1TokenCall {}),
            batch::view(&tag, p.token, IBridgedCash::l2BridgeCall {}),
            batch::view(&tag, p.token, IBridgedCash::decimalsCall {}),
            batch::view(&tag, p.token, IBridgedCash::symbolCall {}),
        ],
    )
    .await?;
    let decimals = batch::decode(&d, IBridgedCash::decimalsCall {})?;
    let symbol = batch::decode(&s, IBridgedCash::symbolCall {})?;
    let remote = batch::decode(&r, IBridgedCash::l1TokenCall {})?;
    let bridge = batch::decode(&b, IBridgedCash::l2BridgeCall {})?;
    let why = if code.is_empty() {
        Some("кода по адресу нет".to_string())
    } else if keccak256(&code) != p.runtime {
        Some(format!("keccak256 кода {:#x} ≠ профиля", keccak256(&code)))
    } else if remote != p.remote {
        Some(format!("l1Token() {remote:#x} ≠ профиля {:#x}", p.remote))
    } else if bridge != p.bridge {
        Some(format!("l2Bridge() {bridge:#x} ≠ профиля {:#x}", p.bridge))
    } else if decimals != USDT_DECIMALS || symbol != USDT_SYMBOL {
        Some(format!(
            "symbol/decimals {symbol}/{decimals} ≠ {USDT_SYMBOL}/{USDT_DECIMALS} мостового USDT"
        ))
    } else {
        None
    };
    match why {
        Some(w) => Err(fail(w)),
        None => Ok(decimals),
    }
}
