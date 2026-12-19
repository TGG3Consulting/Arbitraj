//! Файл: venues/bsc_dex/pools/ledger_state.rs
//! Что делает: решение 580 — чтение пары RouterLedger (SashimiSwap и класс) на одном теге блока и сверка признака класса:
//! держатель = `pair.router()`; keccak(код держателя) = dex.router_runtime_hash (класс держится на коде держателя, Н4);
//! учёт держателя по обоим токенам = getReserves пары; касса = balanceOf(держатель) по обоим токенам. Вид наблюдения
//! (v2_router_ledger): dex.router = держатель (Router02). Вид шага (v2_router_ledger_v5): dex.router — адаптер, его код
//! ∈ dex.module_runtime_hashes и ROUTER() адаптера = держатель. Не сошлось — ошибка (пул недостоверен, ложной цены нет:
//! у обычной V2 нет router()/getTokenInPair — чтение откатится). Перед отправкой — fresh (exec/solidly_gate.rs).
//! Источник: UniswapV2Pair SashimiSwap (Sourcify 1/0x490ccb3c…312b) `router` L479-L480, `_getBalance` L527-L529;
//! UniswapV2Router02 (Sourcify 1/0xe4fe6a45…9410) `getTokenInPair` L882-L889.
//! Кто вызывает: pools/load.rs (подключение, перечтение, one_by_one), pools/per_block_ledger.rs (пачка ответов),
//! exec/solidly_gate.rs (fresh_cap).
//! От чего зависит: node/rpc.rs (пачка JSON-RPC), node/call.rs, pools/direct_module.rs, core/types/pool_ledger.rs.
//! Настройки: dex.router, dex.router_runtime_hash, dex.module_runtime_hashes [DEX вида v2_router_ledger*].

use alloy::sol;
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use serde_json::{Value, json};

use crate::core::types::{PoolState, pool_ledger::LedgerState};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::{call, rpc};
use super::direct_module;
use super::families::Family;
use super::load::Loaded;
use super::registry::Entry;

sol! {
    interface ILedger {
        function router() external view returns (address);
        function getReserves() external view returns (uint112 r0, uint112 r1, uint32 stamp);
        function getTokenInPair(address pair, address token) external view returns (uint256);
        function balanceOf(address account) external view returns (uint256);
        function ROUTER() external view returns (address);
        function getAmountsOut(uint256 amountIn, address[] path) external view returns (uint256[] amounts);
    }
}

/// Запрос пачки: метод и параметры.
pub(crate) type Request = (&'static str, Value);

/// eth_call на теге. Принимает: тег, адрес, вызов. Возвращает: запрос пачки. Ошибок нет.
pub(crate) fn view<C: SolCall>(tag: &Value, to: Address, c: C) -> Request {
    ("eth_call", json!([{"to": to, "data": Bytes::from(c.abi_encode())}, tag]))
}

/// Пачка JSON-RPC произвольной длины одним запросом. Ошибки: узел, элемент пачки с ошибкой, ответ не байты.
pub(crate) async fn read(ctx: &Ctx, req: &[Request]) -> GatewayResult<Vec<Bytes>> {
    let mut out = Vec::with_capacity(req.len());
    for item in rpc::batch(ctx, req).await? {
        let raw = item?;
        out.push(serde_json::from_str(raw.get()).map_err(|e| {
            ctx.err(ErrorCode::BadResponse, format!("RouterLedger: элемент пачки не байты: {e}"))
        })?);
    }
    if out.len() != req.len() {
        return Err(ctx.err(ErrorCode::BadResponse, "RouterLedger: неполная пачка RPC"));
    }
    Ok(out)
}

/// Ошибка признака класса. Принимает: окружение, DEX, что не сошлось. Ошибок нет.
pub(crate) fn wrong(ctx: &Ctx, f: &Family, what: &str) -> crate::gateway::errors::GatewayError {
    ctx.err(ErrorCode::NotApplicable, format!("{} (RouterLedger): {what}", f.title))
}

/// dex.router_runtime_hash DEX. Ошибки: NotConfigured (не задан, ноль, хеш пустого кода).
pub(crate) fn holder_hash(ctx: &Ctx, f: &Family) -> GatewayResult<B256> {
    let key = "dex.router_runtime_hash";
    ctx.dex_text(key, f.id)?
        .parse::<B256>()
        .ok()
        .filter(|h| *h != B256::ZERO && *h != keccak256([]))
        .ok_or_else(|| ctx.not_set(key, "нужен keccak256 кода держателя учёта (Router02)"))
}

/// Сверка адреса из dex.router: у вида наблюдения — это сам держатель; у вида шага — адаптер с принятым кодом и ROUTER()
/// = держатель. Принимает: окружение, DEX, держатель, код и ответ ROUTER() по dex.router (у вида шага). Ошибки: признак.
pub(crate) fn check_router(ctx: &Ctx, f: &Family, holder: Address, adapter: Option<(&Bytes, &Bytes)>) -> GatewayResult<()> {
    let set = ctx.dex_addr("dex.router", f.id)?;
    match adapter {
        None if set == holder => Ok(()),
        None => Err(wrong(ctx, f, "dex.router не совпал с держателем учёта pair.router()")),
        Some((code, route)) => {
            if direct_module::matching_hash(&direct_module::configured(ctx, f.id)?, code).is_none() {
                return Err(wrong(ctx, f, "код адаптера dex.router не входит в dex.module_runtime_hashes"));
            }
            (call::decode::<ILedger::ROUTERCall>(route)? == holder)
                .then_some(())
                .ok_or_else(|| wrong(ctx, f, "ROUTER() адаптера не совпал с держателем учёта"))
        }
    }
}

/// Запросы держателя одной пары: код держателя, учёт по token0/token1, касса по token0/token1. Ошибок нет.
pub(crate) fn holder_calls(tag: &Value, holder: Address, pool: Address, tokens: [Address; 2]) -> Vec<Request> {
    vec![
        ("eth_getCode", json!([holder, tag])),
        view(tag, holder, ILedger::getTokenInPairCall { pair: pool, token: tokens[0] }),
        view(tag, holder, ILedger::getTokenInPairCall { pair: pool, token: tokens[1] }),
        view(tag, tokens[0], ILedger::balanceOfCall { account: holder }),
        view(tag, tokens[1], ILedger::balanceOfCall { account: holder }),
    ]
}

/// Учёт пары равен её резервам. Принимает: ответы getReserves и getTokenInPair×2. Возвращает: учёт. Ошибки: признак, ABI.
pub(crate) fn ledger(ctx: &Ctx, f: &Family, res: &Bytes, l0: &Bytes, l1: &Bytes) -> GatewayResult<[U256; 2]> {
    let r = call::decode::<ILedger::getReservesCall>(res)?;
    let reserves = [U256::from(r.r0), U256::from(r.r1)];
    let book = [call::decode::<ILedger::getTokenInPairCall>(l0)?, call::decode::<ILedger::getTokenInPairCall>(l1)?];
    (book == reserves).then_some(reserves).ok_or_else(|| wrong(ctx, f, "учёт держателя не равен резервам пары"))
}

/// Чтение пары на блоке (подключение, перечтение, перечтение цикла перед сделкой — копия, реестр не пишется).
/// Две пачки на одном теге: (router(), getReserves, у вида шага — код и ROUTER() адаптера) и (код держателя, учёт, касса).
/// Принимает: окружение, DEX, адрес пары, (token0, token1), блок. Возвращает: Loaded с PoolState::Ledger.
/// Ошибки: признак класса (NotApplicable), настройки, узел, ABI.
pub(super) async fn load(ctx: &Ctx, f: &Family, pool: Address, pair: (Address, Address), block: u64) -> GatewayResult<Loaded> {
    let state = at(ctx, f, pool, [pair.0, pair.1], &json!(call::block_tag(block)), block).await?;
    Ok(Loaded { state: PoolState::Ledger(Box::new(state)), ticks: None, bins: None, fee_pips: None })
}

/// Снимок пары на теге (см. load). Ошибки — как load.
async fn at(ctx: &Ctx, f: &Family, pool: Address, tokens: [Address; 2], tag: &Value, block: u64) -> GatewayResult<LedgerState> {
    let generation = ctx.settings.generation();
    let expected = holder_hash(ctx, f)?;
    let mut first = vec![view(tag, pool, ILedger::routerCall {}), view(tag, pool, ILedger::getReservesCall {})];
    let module = f.executor_kind.map(|_| ctx.dex_addr("dex.router", f.id)).transpose()?;
    if let Some(m) = module {
        first.extend([("eth_getCode", json!([m, tag])), view(tag, m, ILedger::ROUTERCall {})]);
    }
    let a = read(ctx, &first).await?;
    let holder = call::decode::<ILedger::routerCall>(&a[0])?;
    check_router(ctx, f, holder, module.map(|_| (&a[2], &a[3])))?;
    let b = read(ctx, &holder_calls(tag, holder, pool, tokens)).await?;
    if b[0].is_empty() || keccak256(&b[0]) != expected {
        return Err(wrong(ctx, f, "код держателя pair.router() не совпал с dex.router_runtime_hash"));
    }
    let snap = from_answers(ctx, f, [&a[1], &b[1], &b[2], &b[3], &b[4]], block, holder)?;
    if generation != ctx.settings.generation() {
        return Err(ctx.err(ErrorCode::StaleData, "RouterLedger: настройки изменились во время чтения"));
    }
    Ok(snap)
}

/// Снимок пары из ответов пачки: [getReserves, getTokenInPair(token0), getTokenInPair(token1), balanceOf(держатель)
/// token0, token1]. Принимает: окружение, DEX, ответы, блок, держатель. Ошибки: учёт ≠ резервам (признак), ABI.
pub fn from_answers(ctx: &Ctx, f: &Family, a: [&Bytes; 5], block: u64, holder: Address) -> GatewayResult<LedgerState> {
    let reserves = ledger(ctx, f, a[0], a[1], a[2])?;
    let cash = [call::decode::<ILedger::balanceOfCall>(a[3])?, call::decode::<ILedger::balanceOfCall>(a[4])?];
    Ok(LedgerState::read(reserves, cash, block, holder))
}

/// Перед отправкой (exec/solidly_gate.rs fresh_cap): у вида шага код адаптера dex.router ∈ dex.module_runtime_hashes и
/// ROUTER() = держатель пары из состояния котировки, на общей голове шага. Принимает: окружение, запись, тег. Ошибки:
/// NoRoute (состояние не того вида), признак (адаптер подменён), настройки, узел.
pub async fn fresh(ctx: &Ctx, e: &Entry, tag: &Value) -> GatewayResult<()> {
    let PoolState::Ledger(s) = &e.pool.state else {
        return Err(ctx.err(ErrorCode::NoRoute, "RouterLedger: состояние пула не того вида"));
    };
    if e.family.executor_kind.is_none() {
        return Ok(());
    }
    let m = ctx.dex_addr("dex.router", e.family.id)?;
    let got = read(ctx, &[("eth_getCode", json!([m, tag])), view(tag, m, ILedger::ROUTERCall {})]).await?;
    check_router(ctx, e.family, s.holder, Some((&got[0], &got[1])))
}

/// Вызов квотера сверки: getAmountsOut держателя из состояния (сверяется только цена — сумма в пределах кассы, Н15).
/// Принимает: состояние, токены входа и выхода, сумму. Возвращает: (адрес держателя, данные вызова). Ошибок нет.
pub fn quoter_call(s: &LedgerState, token_in: Address, token_out: Address, amount: U256) -> (Address, Bytes) {
    let c = ILedger::getAmountsOutCall { amountIn: amount, path: vec![token_in, token_out] };
    (s.holder, c.abi_encode().into())
}
