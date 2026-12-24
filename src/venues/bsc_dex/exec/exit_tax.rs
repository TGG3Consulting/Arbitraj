//! Файл: venues/bsc_dex/exec/exit_tax.rs
//! Что делает: решения 609 и 614 — налог монеты при продаже выхода, измеренный в ТОЙ ЖЕ симуляции пере-замера (решения
//! 247/248), без новых запросов: 1 − дошло до первого пула / списано с кошелька. По нему ядро отличает скрытый налог
//! (монета закрывается) от движения цены (не закрывается) — core/exit_gap.rs.
//! Вокруг обмена в том же запросе читаются остатки монеты (balanceOf): у кошелька и у каждого первого пула.
//! Списано — убыль остатка кошелька, а не событие Transfer: монеты с отражением пишут в событие сумму уже после налога
//! (SMARS, PIG — docs/notes/reflection-facts-2026-11-10.md), другие пишут лишний Transfer сбора. Сбор, правда списанный
//! сверху, в убыль входит. Монеты, которых обмен не взял (V3 без ликвидности, возврат исполнителя), в убыль не входят.
//! Дошло, по надёжности:
//! а) событие Swap пары V2, Solidly, Nomiswap Stable, Aero Basic (вход — по своему остатку) и пула V3, Algebra, Ramses —
//!    только вызванное нашим роутером / исполнителем: монета с авто-ликвидностью (SMARS) сама меняет в той же паре;
//! б) остальные виды (DMM, Liquidity Book, Curve и стейблсвапы, DODO, WooFi, SmarDex, iZi, Metric, Elastic, Maverick,
//!    Basin; хранилища Balancer, Ekubo, Shell; менеджеры Uniswap V4 и Infinity) — прирост остатка пула или хранилища.
//!    Монета пришла в пул ещё от кого-то или ушла из него — не измерен: так монета снимает налог прямо с пула.
//! Не измерен (действует 248): остаток не читается или не вырос — вход лежит не у адреса шага (Fluid — слой ликвидности,
//! Wombat — контракт актива, буфер Balancer V3, модуль-посредник); первый пул V4 / Infinity с крючком, который может
//! менять дельты: он забирает долю уже ИЗ менеджера (tests/data/exit_sale_614: 3 % входа, а менеджеру пришло всё).
//! Кто вызывает: exec/ur_remeasure.rs, exec/executor/sale_probe.rs.
//! От чего зависит: check/{simulate, probe_calls}.rs, pools/{abi_v2v3, hooks, key, registry}.rs, node/abi.rs, ctx.rs.
//! Настройки: dex.vault [DEX] (Infinity), dex.native_wrapped (через exit_gap.rs).

use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, I256, U256};
use rust_decimal::Decimal;

use crate::core::types::{Asset, HookInfo, PoolRef};

use super::super::check::probe_calls as pc;
use super::super::check::simulate::{Call, CallResult, SimLog};
use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::super::pools::abi_v2v3::{IPancakeV3Pool, IUniswapV3Pool, IV2Pair};
use super::super::pools::hooks;
use super::super::pools::key::PoolKey;
use super::super::pools::registry::Entry;
use super::executor::call::ExecCall;

alloy::sol! {
    /// Пул Aero Basic (Dromos-Labs/metadex-public V3/src/pools/Pool.sol): поля как у V2, получатель — вторым.
    interface IAeroPool {
        event Swap(address indexed sender, address indexed to, uint256 in0, uint256 in1, uint256 out0, uint256 out1);
    }
}

/// Что читать вокруг продажи: монета, кошелёк, кто вызывает пулы, где лежит вход первых пулов.
pub struct Reads {
    coin: Address,
    wallet: Address,
    caller: Address,
    at: Vec<Address>,
}

impl Reads {
    /// Продажа через Universal Router. Принимает: окружение, пулы маршрута, монету, (кошелёк, роутер). None — мерить
    /// нечего или нечем: нативная монета, нет первого пула, крючок с правом на дельты, Vault не задан. Ошибок нет.
    pub fn route(
        ctx: &Ctx,
        entries: &[&Entry],
        asset: &Asset,
        who: (Address, Address),
    ) -> Option<Self> {
        let coin = asset
            .contract
            .filter(|_| !super::exit_gap::untaxed(ctx, asset))?;
        // Монета сделки входит только в первый пул доли: дальше по пути её нет.
        let first = entries
            .iter()
            .filter(|e| e.pool.token0 == coin || e.pool.token1 == coin);
        let at = first
            .map(|e| (!skims(e.pool.hooks.as_ref())).then(|| holder(ctx, e))?)
            .collect::<Option<Vec<_>>>()?;
        Self::new(coin, who, at)
    }

    /// Продажа через исполнитель: первые пулы — шаги, берущие монету (у менеджеров адрес шага — PoolManager / Vault).
    pub fn call(ctx: &Ctx, asset: &Asset, c: &ExecCall, wallet: Address) -> Option<Self> {
        if super::exit_gap::untaxed(ctx, asset) {
            return None;
        }
        let first = c.steps.iter().filter(|s| s.tokenIn == c.token_in);
        let at = first
            .map(|s| {
                let key = MANAGED.contains(&s.kind).then(|| PoolKey::read(&s.data));
                let fine = match key {
                    Some(k) => !skims(Some(&hooks::info(&k?))),
                    None => true,
                };
                fine.then_some(s.pool)
            })
            .collect::<Option<Vec<_>>>()?;
        Self::new(c.token_in, (wallet, c.executor), at)
    }

    fn new(coin: Address, who: (Address, Address), mut at: Vec<Address>) -> Option<Self> {
        at.sort();
        at.dedup();
        (!at.is_empty()).then_some(Self {
            coin,
            wallet: who.0,
            caller: who.1,
            at,
        })
    }

    /// Чтения остатков: кошелёк, затем первые пулы. Одни и те же до и после обмена. Ошибок нет.
    pub fn calls(&self) -> Vec<Call> {
        let of = |owner: &Address| pc::balance(self.wallet, self.coin, *owner);
        std::iter::once(&self.wallet)
            .chain(&self.at)
            .map(of)
            .collect()
    }

    /// Налог, %: 1 − дошло до первых пулов / списано (дошло больше — 0). Принимает: итоги calls до обмена, обмен, итоги
    /// calls после. None — не измерен. Ошибок нет.
    pub fn tax(
        &self,
        before: &[CallResult],
        sale: &CallResult,
        after: &[CallResult],
    ) -> Option<Decimal> {
        let units = |r: &[CallResult]| r.iter().map(pc::u256).collect::<Option<Vec<_>>>();
        let (b, a) = (units(before)?, units(after)?);
        if b.len() != self.at.len() + 1 || a.len() != b.len() {
            return None;
        }
        let paid = b[0].checked_sub(a[0]).filter(|x| !x.is_zero())?;
        let mut got = U256::ZERO;
        for (i, pool) in self.at.iter().enumerate() {
            let input = swapped(&sale.logs, *pool, self.caller)
                .or_else(|| self.grown(&sale.logs, *pool, (b[i + 1], a[i + 1])))
                .filter(|x| !x.is_zero())?;
            got = got.checked_add(input)?;
        }
        // Доля в миллионных процента (6 знаков): целые числа, без потери на 18 decimals.
        let lost = paid
            .saturating_sub(got)
            .checked_mul(U256::from(100_000_000u64))?
            / paid;
        Some(Decimal::new(i64::try_from(lost).ok()?, 6).normalize())
    }

    /// Вход пула по приросту его остатка. None — остаток не вырос, монета пришла в пул ещё от кого-то или ушла из него:
    /// снятый с пула налог от комиссии протокола по переводу не отличить. Ошибок нет.
    fn grown(&self, logs: &[SimLog], pool: Address, (b, a): (U256, U256)) -> Option<U256> {
        let ours = [self.wallet, self.caller];
        let alien = logs
            .iter()
            .filter(|l| l.address == self.coin)
            .filter_map(|l| {
                IERC20::Transfer::decode_raw_log(l.topics.iter().copied(), &l.data).ok()
            })
            .any(|t| t.from == pool || t.to == pool && !ours.contains(&t.from));
        a.checked_sub(b).filter(|x| !x.is_zero() && !alien)
    }
}

/// Виды шагов менеджера у исполнителя: UNI_V4, INF_CL, INF_BIN (contracts/ArbExecutor.sol); данные шага — ключ пула.
const MANAGED: [u8; 3] = [19, 20, 21];

/// Может ли крючок забрать часть входа или выхода из менеджера (права менять дельты). Ошибок нет.
fn skims(h: Option<&HookInfo>) -> bool {
    h.is_some_and(|h| h.before_swap_returns_delta || h.after_swap_returns_delta)
}

/// Куда пул принимает вход: Infinity — Vault, остальные — адрес пула или менеджера. None — Vault не задан.
fn holder(ctx: &Ctx, e: &Entry) -> Option<Address> {
    match (&e.pool.reference, &e.key) {
        (PoolRef::Singleton { .. }, Some(PoolKey::Infinity(_))) => {
            ctx.dex_addr("dex.vault", e.family.id).ok()
        }
        (r, _) => Some(r.address()),
    }
}

/// Вход пула по его событиям Swap, вызванным `caller` (sender события). Первые два слова данных: V2 и Aero — amount0In,
/// amount1In вместе с комиссией; V3 — дельты пула (вход положителен). None — таких событий нет или вход неоднозначен.
fn swapped(logs: &[SimLog], pool: Address, caller: Address) -> Option<U256> {
    let v3 = [
        IPancakeV3Pool::Swap::SIGNATURE_HASH,
        IUniswapV3Pool::Swap::SIGNATURE_HASH,
    ];
    let aero = IAeroPool::Swap::SIGNATURE_HASH;
    let mut sum = None;
    let ours = |l: &&SimLog| l.address == pool && l.topics.get(1) == Some(&caller.into_word());
    for l in logs.iter().filter(ours) {
        let word = |i: usize| l.data.get(32 * i..32 * (i + 1)).map(U256::from_be_slice);
        let is_v3 = v3.contains(&l.topics[0]);
        if !is_v3 && ![IV2Pair::Swap::SIGNATURE_HASH, aero].contains(&l.topics[0]) {
            continue;
        }
        let came = |x: &U256| !x.is_zero() && !(is_v3 && I256::from_raw(*x).is_negative());
        let mut inputs = [word(0)?, word(1)?].into_iter().filter(came);
        let (Some(input), None) = (inputs.next(), inputs.next()) else {
            return None;
        };
        sum = Some(sum.unwrap_or(U256::ZERO).checked_add(input)?);
    }
    sum
}
