//! Файл: venues/bsc_dex/exec/module/reserve.rs
//! Что делает: решение 704 — запас ETH модуля EtherVista (contracts/EtherVistaAdapter.sol): роутер EtherVista берёт плату за продажу
//! вперёд, модуль платит её из запаса и каждой продажей восстанавливает. Без запаса продажа откатывается («fee reserve»), покупке он
//! не нужен. get — сколько сейчас; change — внести (fundReserve) или забрать (withdrawReserve) ТОЛЬКО по кнопке человека с
//! подтверждением: очередь кошелька, предел цены газа из окна, квитанция. Распоряжается только кошелёк, который разместил модуль.
//! Кто вызывает: venue_module.rs. От чего зависит: pools/ethervista_reserve.rs, exec/txs.rs, wallet/{signer, nonce}.rs.
//! Настройки: dex.gas_ticker; через вызываемые — dex.router, dex.module_runtime_hashes, send.*, channel.*.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use crate::core::types::TxOutcome;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::modules::{ModulePlaced, ModuleReserve, ModuleReserveReq};
use crate::storage::journal::Level;

use super::super::super::ctx::Ctx;
use super::super::super::pools::ethervista_reserve;
use super::super::super::wallet::{nonce::Nonces, signer};
use super::super::txs::{self, Env};
use super::busy::Busy;
use super::deploy::tell;

alloy::sol! {
    function fundReserve() external payable;
    function withdrawReserve(uint256 amount) external;
}

/// Запас модуля DEX `id`. Ошибки: как ethervista_reserve::own; ключ кошелька.
pub async fn get(ctx: &Ctx, id: &str) -> GatewayResult<ModuleReserve> {
    let wallet = signer::address(ctx)?;
    let (module, owner, balance) = ethervista_reserve::own(ctx, id).await?;
    Ok(ModuleReserve {
        dex: id.to_string(),
        module,
        owner,
        mine: owner == wallet,
        balance_wei: balance.to_string(),
        gas_ticker: ctx.text("dex.gas_ticker").unwrap_or_default(),
    })
}

/// Число wei запроса больше нуля. None — не число или ноль. Ошибок нет.
fn wei(text: &str) -> Option<U256> {
    text.trim().parse::<U256>().ok().filter(|v| !v.is_zero())
}

/// Что отправить: (данные, сумма транзакции). Принимает: запрос, запас сейчас. Ошибки (текст): сумма не задана; запаса меньше.
pub(super) fn call(r: &ModuleReserveReq, have: U256) -> Result<(Bytes, U256), String> {
    let amount = wei(&r.amount_wei).ok_or("сумма запаса не задана")?;
    if !r.take {
        return Ok((fundReserveCall {}.abi_encode().into(), amount));
    }
    if amount > have {
        return Err(format!("в запасе {have} wei — меньше запрошенных {amount}"));
    }
    Ok((withdrawReserveCall { amount }.abi_encode().into(), U256::ZERO))
}

/// Решение 707 (Н7): исход отправки неизвестен — к тексту, что делать. Ошибок нет.
pub(super) fn unknown(mut e: GatewayError, module: Address, take: bool) -> GatewayError {
    let what = if take { "Возврат запаса" } else { "Взнос запаса" };
    e.message = format!("{}. {what} модуля {module:#x} мог попасть в блок: не повторяйте — найдите транзакцию и нажмите «Показать запас»", e.message);
    e
}

/// Внести или забрать запас по подтверждению. Ошибки: NotApplicable — нет суммы или предела, кошелёк не владелец, запаса меньше,
/// модуль занят другим действием; отправка (каналы, nonce, OutcomeUnknown); откат транзакции — SwapReverted.
pub async fn change(ctx: &Ctx, (env, nonces): (&Env, &Nonces), r: &ModuleReserveReq) -> GatewayResult<ModulePlaced> {
    let no = |why: String| ctx.err(ErrorCode::NotApplicable, why);
    let cap = r.max_gas_price_wei.as_deref().and_then(wei).ok_or_else(|| no("не задан предел цены газа — подтвердите его в окне".into()))?;
    let _busy = Busy::take(ctx, &r.dex)?;
    let slot = nonces.acquire_as(ctx, "запас модуля", "").await?;
    // Решение 707 (Н2): забрать своё можно всегда; вносить — только на модуль, привязанный к рабочему роутеру.
    let (module, owner, have): (Address, Address, U256) =
        if r.take { ethervista_reserve::own(ctx, &r.dex).await? } else { ethervista_reserve::state(ctx, &r.dex).await? };
    if owner != slot.from {
        return Err(no(format!("запасом модуля {module:#x} распоряжается кошелёк {owner:#x}, а выбран {:#x}", slot.from)));
    }
    let (data, value) = call(r, have).map_err(no)?;
    let d = match txs::send_capped(env, &slot, (module, data, value), txs::Goal::Withdraw, None, Some(cap)).await {
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            let e = unknown(e, module, r.take);
            tell(ctx, env, false, &e.message).await; // вкладку могли закрыть
            return Err(e);
        }
        other => other?,
    };
    drop(slot);
    if d.chain.outcome != TxOutcome::Included {
        return Err(ctx.err(ErrorCode::SwapReverted, format!("запас модуля не изменён: транзакция {:?}", d.chain.outcome)));
    }
    let text = format!("Запас модуля {module:#x}: {} (tx {})", if r.take { "забран на кошелёк" } else { "внесён" }, d.chain.hash);
    ctx.log(Level::Info, "dex.module", text.clone(), None).await; // суммы — в интерфейсе, в журнал не пишутся
    Ok(ModulePlaced { address: module, chain: Some(d.chain), saved: true, text })
}
