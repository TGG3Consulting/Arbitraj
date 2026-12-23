//! Файл: venues/bsc_dex/exec/native.rs
//! Что делает: нативная монета BNB в сделке DEX (решение 62). Ядро торгует BNB как монетой с адресом обёртки WBNB
//! (dex.native_wrapped, core/native.rs), а в кошельке и на бирже это нативный BNB:
//! - продажа: BNB уходит с транзакцией (value) → WRAP_ETH(роутер) → обмен WBNB → USDT, первый шаг каждой доли платит
//!   роутер (без Permit2), проверка USDT — BALANCE_CHECK_ERC20 как обычно;
//! - покупка: обмен USDT → WBNB на роутер → UNWRAP_WETH(кошелёк, сумма минимумов) — на кошелёк приходит нативный BNB;
//! - резерв на газ (risk.min_bnb_balance) сделкой не тратится: сумма и газ транзакции — только сверх него;
//! - факт по событиям WBNB Deposit / Withdrawal роутера (WETH9), а не Transfer на кошелёк;
//! - через пул форка V2 и вид без своего пути (только исполнитель) сделки BNB нет — trade_path (причина для пробы).
//!
//! Почему внутри одной транзакции, а не отдельной транзакцией обёртки: WRAP_ETH / UNWRAP_WETH — официальные команды
//! обоих Universal Router (exec/ur.rs), одна транзакция — один газ и одна очередь nonce, нет второй транзакции, которая
//! может не попасть в блок между обёрткой и обменом, и минимум проверяется в той же транзакции (решение 40).
//!
//! Кто вызывает: exec/trade.rs, exec/trade_smart.rs, exec/result.rs, check/native_probe.rs, quote/*, wallet/*.
//! От чего зависит: exec/chain.rs (Step), pools/families.rs (Family), ctx.rs, wallet/balances.rs, num.rs.
//! Настройки: dex.native_ticker, dex.native_wrapped [bsc_dex]; risk.min_bnb_balance (по площадке, иначе система).
//!
//! WETH9: deposit() → Deposit(dst, wad), withdraw(wad) → Withdrawal(src, wad) —
//! https://github.com/gnosis/canonical-weth/blob/0dd1ea3e295eef916d0c6223ec63141137d22d67/contracts/WETH9.sol#L25-L42 ;
//! WBNB в BSC — тот же контракт (weth9 Universal Router в BSC, exec/ur.rs).

use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, Bytes, U256};
use rust_decimal::Decimal;

use crate::core::types::{Asset, PoolKind, Side};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::num;
use super::super::pools::families::Family;
use super::super::send::track::Receipt;
use super::super::send::{self, tx};
use super::super::wallet::balances;
use super::chain::Step;
use super::txs::Env;

alloy::sol! {
    interface IWETH9 {
        event Deposit(address indexed dst, uint256 wad);
        event Withdrawal(address indexed src, uint256 wad);
    }
}

/// Нативная монета в плане обмена.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrap {
    /// Обычный токен.
    None,
    /// Продажа BNB: обернуть столько wei (value транзакции) первой командой.
    Wrap(U256),
    /// Покупка BNB: развернуть весь WBNB роутера на кошелёк последней командой.
    Unwrap,
}

/// Обёртка нативной монеты по настройкам. None — dex.native_ticker или dex.native_wrapped не заданы. Ошибок нет.
pub fn wrapped(ctx: &Ctx) -> Option<(String, Address)> {
    Some((
        ctx.text("dex.native_ticker").ok()?,
        ctx.addr("dex.native_wrapped").ok()?,
    ))
}

/// Настроенный тикер денежной стороны. Даже при неполной настройке обёртки выплате
/// потребуется доказательство перевода нативной валюты.
pub fn cash_ticker(ctx:&Ctx,ticker:&str)->bool{
    !ticker.trim().is_empty() && ctx.text("dex.native_ticker").is_ok_and(|t|t==ticker)
}
/// Настроенная нативная денежная сторона должна совпасть по тикеру и контракту обёртки.
pub fn cash(ctx: &Ctx, ticker: &str, token: Address) -> bool {
    !token.is_zero() && wrapped(ctx).is_some_and(|(t, w)| t == ticker && w == token)
}
/// Нативная ли монета: адрес = dex.native_wrapped и тикер = dex.native_ticker (монета биржи без адреса, которой ядро
/// дало адрес обёртки). Токен WBNB, который биржа сама перечисляет с адресом под другим тикером, — обычный токен.
pub fn is_native(ctx: &Ctx, a: &Asset) -> bool {
    wrapped(ctx).is_some_and(|(t, w)| a.ticker == t && a.contract == Some(w))
}

/// Виды пулов, через которые путь нативной монеты сети (dex.native_ticker) проверен живой записью узла (решение 62,
/// принято по BSC): V2 и V3 (UR PancakeSwap и Uniswap, tests/data/native_2026-10-25). V4 (Infinity CL/Bin, Uniswap V4)
/// закрыты на всех сетях: на BSC пулов WBNB/USDT Infinity в справочнике индексатора нет (пулы Infinity с BNB — с нативной
/// валютой 0x0, их Тигран пока не берёт), проверить не на чем; на Base и Ethereum исполнения нативной монеты через пул V4
/// тоже нет — adapt ниже (Universal Router) отказывает не-V2/V3, исполнитель v2 шаг менеджера (singleton) на стороне
/// нативной монеты не берёт (exec/native_exec.rs::exec_ok).
pub fn pool_ok(kind: PoolKind) -> bool {
    matches!(kind, PoolKind::V2 | PoolKind::V3)
}

/// Идёт ли сделка с BNB через пул этого вида — и тогда есть что мерить пробой WRAP/UNWRAP (check/native_probe.rs).
/// BNB обёртывается/развёртывается только командой Universal Router своей фабрики (WRAP_ETH / UNWRAP_WETH, adapt выше;
/// в бандле — exec/bundle_native.rs). Форк (свой classic V2 Router): прямой путь форки не берёт
/// (quote/classic_direct.rs::tradable), графовый маршрут BNB через ногу форка неисполним (quote/graph_exec.rs), бандл
/// такую ногу не собирает (exec/bundle.rs). Вид без своего пути (tradable = false): нативная монета через
/// исполнитель не идёт (exec/executor/mod.rs::takes, exec/executor/trade.rs). Принимает: вид пула.
/// Возвращает: Ok — путь сделки BNB есть (Universal Router); Err — точная причина, почему его нет. Ошибок иных нет.
pub fn trade_path(f: &Family) -> Result<(), String> {
    if !f.tradable {
        return Err(format!(
            "{}: сделки BNB через этот пул нет — своего Universal Router у вида нет, а через контракт-исполнитель \
             нативная монета не идёт (решение 122) — проба WRAP/UNWRAP не нужна",
            f.title
        ));
    }
    if f.fork {
        return Err(format!(
            "{}: сделки BNB через этот пул нет — у форка свой classic V2 Router без обёртки WBNB в сделке (прямой путь \
             форки не берёт, графовый маршрут BNB через ногу форка неисполним) — проба WRAP/UNWRAP не нужна",
            f.title
        ));
    }
    Ok(())
}

/// Переделывает шаги долей под нативную монету. Продажа — первый шаг каждой доли платит роутер своей точной суммой
/// (после WRAP_ETH на сумму всех долей); покупка — последний шаг отдаёт роутеру (дальше UNWRAP_WETH).
/// Принимает: сторону, доли. Возвращает: режим плана. Ошибки: NoRoute — пул на стороне нативной монеты не V2/V3 (pool_ok).
pub fn adapt(ctx: &Ctx, side: Side, legs: &mut [Vec<Step>]) -> GatewayResult<Wrap> {
    // Решение 584 (И6): нативная монета сделки и нативный пул Uniswap V4 на пути — отказ всегда (exec/chain_native.rs).
    super::chain_native::refuse_62(ctx, legs)?;
    let mut total = U256::ZERO;
    for leg in legs.iter_mut() {
        let s = match side {
            Side::Sell => leg.first_mut(),
            Side::Buy => leg.last_mut(),
        }
        .ok_or_else(|| ctx.err(ErrorCode::Internal, "доля без шагов"))?;
        if !pool_ok(s.entry.pool.kind) {
            let native_t = super::super::place_label::native(ctx);
            return Err(ctx.err(
                ErrorCode::NoRoute,
                format!(
                    "{}: {native_t} через пул V4 не поддержан — нет живой проверки WRAP/UNWRAP (решение 62)",
                    s.entry.family.title
                ),
            ));
        }
        match side {
            Side::Sell => {
                s.from_wallet = false;
                total = total.saturating_add(s.order.amount_in);
            }
            Side::Buy => s.to_wallet = false,
        }
    }
    Ok(match side {
        Side::Sell => Wrap::Wrap(total),
        Side::Buy => Wrap::Unwrap,
    })
}

/// Резерв на газ не тратится: BNB кошелька − value − газ этой транзакции (лимит eth_estimateGas с запасом × цена газа —
/// та же, что при отправке: exec/txs.rs) ≥ risk.min_bnb_balance. Принимает: окружение, кошелёк, адрес и данные
/// транзакции, value (wei). Ошибки: InsufficientBalance (сверх резерва не хватает), NotConfigured (резерв не задан,
/// каналы), узел (оценка газа — откат вызова тоже здесь).
pub async fn reserve_ok(
    env: &Env,
    wallet: Address,
    (to, data): (Address, &Bytes),
    value: U256,
) -> GatewayResult<()> {
    let ctx = &env.ctx;
    // Аудит 28.11.2026: резерв — по площадке (значение площадки, иначе вся система), в монете газа площадки.
    let reserve = ctx.dec("risk.min_bnb_balance")?;
    let unit = super::super::gas_ticker::read(ctx)?;
    let price = if super::super::send::gas_mode::read(ctx)?.strict_type2() {
        let ready = send::select(ctx, &env.stats)?;
        super::tx_fee::price(env, &ready, None).await?.cap()
    } else {
        env.gas
            .wei(ctx, &env.heads)
            .await?
            .max(send::planned_floor(ctx)?)
    };
    let gas = tx::limit(ctx, wallet, to, data, value).await?;
    let wei = value
        .saturating_add(price.saturating_mul(U256::from(gas)))
        .saturating_add(env.gas.extra(ctx, gas, 1)?);
    let spend = num::to_decimal(wei, num::BNB_DECIMALS).ok_or_else(|| {
        ctx.err(
            ErrorCode::BadResponse,
            format!("{wei} wei не переводится в {unit}"),
        )
    })?;
    let have = balances::bnb(ctx, wallet).await?;
    if have - spend < reserve {
        return Err(ctx.err(
            ErrorCode::InsufficientBalance,
            format!(
                "{unit}: нужно {spend} (сумма + газ), а сверх резерва на газ {reserve} (risk.min_bnb_balance) на кошельке только {}",
                (have - reserve).max(Decimal::ZERO)
            ),
        ));
    }
    Ok(())
}

/// Сколько WBNB роутер обернул (Deposit, продажа) или развернул (Withdrawal, покупка) по квитанции — столько монет BNB
/// реально ушло из сделки или пришло на кошелёк. Принимает: квитанцию, WBNB, роутер, сторону. Ошибок нет.
pub fn moved(r: &Receipt, wbnb: Address, router: Address, side: Side) -> U256 {
    moved_logs(&r.logs, wbnb, router, side)
}

/// Суммирует только события проверенной обёртки и роутера в квитанции или архивном кадре.
pub(super) fn moved_logs(
    logs: &[alloy::rpc::types::Log],
    wbnb: Address,
    router: Address,
    side: Side,
) -> U256 {
    logs.iter()
        .filter(|l| l.address() == wbnb)
        .filter_map(|l| match side {
            Side::Sell => IWETH9::Deposit::decode_log_data(&l.inner.data)
                .ok()
                .filter(|e| e.dst == router)
                .map(|e| e.wad),
            Side::Buy => IWETH9::Withdrawal::decode_log_data(&l.inner.data)
                .ok()
                .filter(|e| e.src == router)
                .map(|e| e.wad),
        })
        .fold(U256::ZERO, |a, b| a.saturating_add(b))
}
