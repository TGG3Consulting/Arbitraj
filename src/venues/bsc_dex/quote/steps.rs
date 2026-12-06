//! Файл: venues/bsc_dex/quote/steps.rs
//! Что делает: затраты одного шага пути (решения 35, 52) — у каждого обмена своя строка с шагом маршрута (Cost::with_step):
//! газ обмена в этом пуле (BNB), комиссия пула (в токене входа шага), налог монеты на её шаге (покупка — шаг, где
//! монета на выходе; продажа — где на входе) — налог ИМЕННО пула этого шага (решение 146, quote/pool_tax.rs), влияние крючка (в токене выхода шага). Комиссия, налог и крючок уже
//! в цене (in_price = true — для прозрачности), газ — отдельно. Валюта каждой затраты — тикер, который ядро может
//! пересчитать: USDT (venue.quote_asset), тикер монеты, тикер промежуточной (биржи или «BNB» для WBNB).
//! Кто вызывает: quote/costs.rs.
//! От чего зависит: quote/path.rs, quote/pool_quote.rs (комиссия V4), quote/pool_tax.rs (налог пула шага), pools/mids.rs, num.rs, core/types (Cost, RouteStep).
//! Настройки: dex.v2_fee_pct [вид пула V2].
//!
//! Проскальзывания отдельным видом затраты нет (ответ техлида, Issue #7): цена каждого шага уже посчитана по реальной
//! ликвидности его пула (математика пула — в средней цене котировки), а exec.dex_slippage_pct — защита минимумом выхода
//! при исполнении, не затрата.
//! Шаг маршрута и валюты затрат — стык core/types/cost.rs (RouteStep, Cost::with_step) и ответ ядра в PR #25.

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{Cost, CostKind, PoolKind, PoolState, RouteStep, Side, TokenTaxes};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::{algebra_fee, crypto_swap, solidly_fee};
use super::super::num;
use super::super::pools::mids::Mids;
use super::super::pools::registry::Entry;
use super::path::{Hop, Path};
use super::pool_quote::swap_fee;
use super::pool_tax::step_pct;

/// Тикеры токенов пути для затрат.
pub struct Names<'a> {
    pub usdt: (Address, &'a str),
    pub coin: (Address, &'a str),
    pub mids: &'a Mids,
    /// Решение 416: тикер газа сети (dex.gas_ticker) — им пишется газ шага.
    pub gas: &'a str,
}

impl Names<'_> {
    /// Тикер токена. Ошибки: BadResponse — токен не USDT, не монета и не промежуточная.
    pub fn of(&self, ctx: &Ctx, a: Address) -> GatewayResult<String> {
        if a == self.usdt.0 {
            Ok(self.usdt.1.to_string())
        } else if a == self.coin.0 {
            Ok(self.coin.1.to_string())
        } else {
            self.mids.ticker(a).ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    format!("тикер токена {a} неизвестен — затрату не пересчитать"),
                )
            })
        }
    }

    /// Шаг маршрута «вход → выход» с номером (с 1). Ошибки: как у of.
    pub fn step(
        &self,
        ctx: &Ctx,
        index: u32,
        from: Address,
        to: Address,
    ) -> GatewayResult<RouteStep> {
        Ok(RouteStep {
            index,
            from: self.of(ctx, from)?,
            to: self.of(ctx, to)?,
            from_token: Some(from),
            to_token: Some(to),
        })
    }
}

/// Затраты всех шагов пути. Принимает: путь, сторону, налоги монеты из проверки (запасные — когда монета сделки не
/// монета пула шага, quote/pool_tax.rs step_pct), цену газа (wei), тикеры.
/// Ошибки: BadResponse (числа, тикер), NotConfigured (dex.v2_fee_pct).
pub fn path_costs(
    ctx: &Ctx,
    p: &Path,
    side: Side,
    t: &TokenTaxes,
    gas_wei: U256,
    names: &Names<'_>,
) -> GatewayResult<Vec<Cost>> {
    let coin = names.coin.0;
    let mut out = Vec::new();
    for (i, h) in p.hops.iter().enumerate() {
        let step = names.step(ctx, i as u32 + 1, h.token_in, h.token_out)?;
        let (from, to) = (step.from.clone(), step.to.clone());
        let pct = |kind: CostKind, amount: Decimal, rate: Decimal| {
            // Штатные значения: прежние порядок операций и округление.
            if let Some(product) = amount.checked_mul(rate) {
                return Ok(product / Decimal::ONE_HUNDRED);
            }
            let result = wide_percent(amount, rate);
            static REPORTED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !REPORTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!(venue = %ctx.place.id, pool = ?h.entry.pool.reference,
                    block = h.entry.pool.block, step = step.index, from = %from, to = %to, ?side,
                    ?kind, %amount, %rate, ?result, "dex.quote.percent_wide");
            }
            result.ok_or_else(|| ctx.err(ErrorCode::BadResponse,
                format!("затраты шага {} ({} → {}), {kind:?}: {rate}% от {amount} вне диапазона Decimal", step.index, from, to)))
        };
        let add = |out: &mut Vec<Cost>, kind, amount, asset: &str, in_price| {
            out.push(Cost::new(kind, amount, asset, in_price).with_step(step.clone()));
        };
        add(
            &mut out,
            CostKind::Gas,
            gas_bnb(ctx, gas_wei, h)?,
            names.gas,
            false,
        );
        if let PoolState::YieldBasisLev(s) = &h.entry.pool.state {
            let fee = s
                .output_fee(h.token_in, h.swapped.amount_in)
                .and_then(|raw| num::to_decimal(raw, h.dec_out))
                .ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "YieldBasis: комиссия LEVAMM в валюте выплаты недоступна",
                    )
                })?;
            add(&mut out, CostKind::PoolFee, fee, &to, true);
        } else if let PoolState::BancorV3(s) = &h.entry.pool.state {
            let (paid, got) = (h.swapped.amount_in, h.swapped.amount_out);
            let by_input = |by| {
                s.swap(h.token_in, by, if by { paid } else { got }, false)
                    .filter(|f| f.spent == paid && f.received == got)
            };
            let fee = by_input(side == Side::Sell)
                .or_else(|| by_input(side == Side::Buy))
                .ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "Bancor V3: размеры не соответствуют способу расчёта",
                    )
                })?;
            for (asset, n) in fee.fees.into_iter().flatten().filter(|(_, n)| !n.is_zero()) {
                let (decimals, symbol) = if asset == s.bnt {
                    (
                        s.bnt_decimals,
                        if h.token_out == s.bnt {
                            to.as_str()
                        } else {
                            "BNT"
                        },
                    )
                } else {
                    (h.dec_out, to.as_str())
                };
                let v = num::to_decimal(n, decimals).ok_or_else(|| {
                    ctx.err(ErrorCode::BadResponse, "Bancor V3: комиссия вне диапазона")
                })?;
                add(&mut out, CostKind::PoolFee, v, symbol, true);
            }
        } else if let PoolState::UniswapV1(s) = &h.entry.pool.state {
            // A normal BUY is priced backwards; sequential graph fills may instead already carry an exact-input quote.
            let inputs = (h.swapped.amount_in, h.swapped.amount_out);
            let by_input = |exact_in| {
                s.swap(
                    h.token_in,
                    exact_in,
                    if exact_in { inputs.0 } else { inputs.1 },
                )
                .filter(|f| (f.spent, f.received) == inputs)
            };
            let f = by_input(side == Side::Sell)
                .or_else(|| by_input(side != Side::Sell))
                .ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "Uniswap V1: размер или промежуточная выплата изменились",
                    )
                })?;
            let fee = crate::core::types::uniswap_v1::UniswapV1State::fee_percent();
            add(
                &mut out,
                CostKind::PoolFee,
                pct(CostKind::PoolFee, h.pool_in, fee)?,
                &from,
                true,
            );
            if s.dual() {
                let eth = num::to_decimal(f.eth, num::BNB_DECIMALS).ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "Uniswap V1: промежуточный ETH вне пределов",
                    )
                })?;
                add(
                    &mut out,
                    CostKind::PoolFee,
                    pct(CostKind::PoolFee, eth, fee)?,
                    names.gas,
                    true,
                );
            }
        } else if let PoolState::Rubicon(book) = &h.entry.pool.state {
            let exact_in = side == Side::Sell;
            let p = book
                .plan(
                    h.token_in,
                    exact_in,
                    if exact_in {
                        h.swapped.amount_in
                    } else {
                        h.swapped.amount_out
                    },
                )
                .filter(|p| p.spent == h.swapped.amount_in && p.received == h.swapped.amount_out)
                .ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "Rubicon Classic: нет подтверждения комиссии выбранных заявок",
                    )
                })?;
            let fee = num::to_decimal(p.fees, h.dec_in).ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "Rubicon Classic: переполнение комиссии",
                )
            })?;
            add(&mut out, CostKind::PoolFee, fee, &from, true);
        } else if let PoolState::Carbon(state) = &h.entry.pool.state {
            let target = side == Side::Buy;
            let size = if target {
                h.swapped.amount_out
            } else {
                h.swapped.amount_in
            };
            let (decimals, symbol) = if target {
                (h.dec_in, &from)
            } else {
                (h.dec_out, &to)
            };
            let fee = u128::try_from(size)
                .ok()
                .and_then(|n| super::super::math::carbon_match::plan(state, h.token_in, target, n))
                .and_then(|p| num::to_decimal(U256::from(p.fee), decimals))
                .ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "Carbon: не подтверждена общая комиссия по заявкам",
                    )
                })?;
            add(&mut out, CostKind::PoolFee, fee, symbol, true);
        } else if let PoolState::UmbraeDamm(state) = &h.entry.pool.state {
            let f =
                super::super::math::umbrae_damm::fill(state, h.token_in, true, h.swapped.amount_in)
                    .ok_or_else(|| {
                        ctx.err(
                            ErrorCode::BadResponse,
                            "Umbrae DAMM: не подтверждена комиссия обмена",
                        )
                    })?;
            let (decimals, symbol) = if h.token_in == state.tokens[state.fee_side] {
                (h.dec_in, &from)
            } else {
                (h.dec_out, &to)
            };
            let fee = num::to_decimal(f.fee, decimals).ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "Umbrae DAMM: комиссия не представима",
                )
            })?;
            add(&mut out, CostKind::PoolFee, fee, symbol, true);
        } else if let PoolState::MintClub(state) = &h.entry.pool.state {
            let mint = h.token_in == state.reserve;
            let n = if mint {
                h.swapped.amount_out
            } else {
                h.swapped.amount_in
            };
            let (decimals, symbol) = if mint {
                (h.dec_in, &from)
            } else {
                (h.dec_out, &to)
            };
            let fee = super::super::math::mint_club::fill(state, h.token_in, !mint, n)
                .and_then(|f| num::to_decimal(f.royalty, decimals))
                .ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "Mint Club: не подтверждена комиссия в резервном активе",
                    )
                })?;
            add(&mut out, CostKind::PoolFee, fee, symbol, true);
        } else if let PoolState::Virtuals(state) = &h.entry.pool.state {
            let (raw, asset) = super::super::math::virtuals::charge(state, h.token_in, &h.swapped)
                .ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "Virtuals: не удалось проверить налог на VIRTUAL",
                    )
                })?;
            let (decimals, symbol) = if h.token_in == asset {
                (h.dec_in, &from)
            } else {
                (h.dec_out, &to)
            };
            let value = num::to_decimal(raw, decimals).ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "Virtuals: налог не помещается в Decimal",
                )
            })?;
            add(&mut out, CostKind::PoolFee, value, symbol, true);
        } else if let PoolState::EtherVista(state) = &h.entry.pool.state {
            let fee = if h.token_in == state.wrapped {
                state.buy_fee
            } else {
                state.sell_fee
            };
            let amount = num::to_decimal(fee, num::BNB_DECIMALS).ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "EtherVista: плата в ETH не помещается в Decimal",
                )
            })?;
            add(&mut out, CostKind::PoolFee, amount, names.gas, true);
        } else if let PoolState::Memebox(state) = &h.entry.pool.state {
            let fee = super::super::math::memebox::charged(
                state,
                h.token_in == h.entry.pool.token0,
                h.swapped.amount_in,
            )
            .and_then(|raw| num::to_decimal(raw, h.dec_in))
            .ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "Memebox: не подтверждена комиссия собственного входа",
                )
            })?;
            add(&mut out, CostKind::PoolFee, fee, &from, true);
        } else {
            add(
                &mut out,
                CostKind::PoolFee,
                pct(
                    CostKind::PoolFee,
                    h.pool_in,
                    fee_for_input(ctx, &h.entry, h.token_in, h.swapped.amount_in)?,
                )?,
                &from,
                true,
            );
        }
        if let PoolState::CandySwap(state) = &h.entry.pool.state {
            let fee =
                super::super::math::v2::fee_ratio(super::pool_quote::v2_fee_pct(ctx, &h.entry)?)
                    .ok_or_else(|| {
                        ctx.err(ErrorCode::BadResponse, "CandySwap: неверная комиссия пары")
                    })?;
            let (_, next) = super::super::math::candy::funded(
                state,
                h.token_in == h.entry.pool.token0,
                fee,
                true,
                h.swapped.amount_in,
            )
            .ok_or_else(|| {
                ctx.err(
                    ErrorCode::NoRoute,
                    "CandySwap: не восстановлен выход до удержания",
                )
            })?;
            let output = usize::from(h.token_in == h.entry.pool.token0);
            let gross = state.balances[output] - next.balances[output];
            let cut = gross
                - super::super::math::candy::net(gross, state.payout_bps).ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "CandySwap: удержание не представимо",
                    )
                })?;
            let cost = num::to_decimal(cut, h.dec_out).ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "CandySwap: сумма комиссии не представима",
                )
            })?;
            add(&mut out, CostKind::PoolFee, cost, &to, true);
        }
        if side == Side::Buy && h.token_out == coin {
            add(
                &mut out,
                CostKind::BuyTax,
                pct(
                    CostKind::BuyTax,
                    p.coins,
                    step_pct(&h.entry, &h.usable, coin, side, t),
                )?,
                &from_coin(names),
                true,
            );
        }
        if side == Side::Sell && h.token_in == coin {
            add(
                &mut out,
                CostKind::SellTax,
                pct(
                    CostKind::SellTax,
                    p.coins,
                    step_pct(&h.entry, &h.usable, coin, side, t),
                )?,
                &from_coin(names),
                true,
            );
        }
        add(
            &mut out,
            CostKind::HookImpact,
            pct(CostKind::HookImpact, h.pool_out, h.usable.hook_pct)?,
            &to,
            true,
        );
    }
    Ok(out)
}

/// Только после переполнения промежуточного произведения Decimal: мантиссы по 96 бит
/// дают точное произведение не более 192 бит. Процент вносит два десятичных знака.
/// По достижении границы Decimal округляем один раз к ближайшему, середину — к чётному.
#[cold]
fn wide_percent(amount: Decimal, rate: Decimal) -> Option<Decimal> {
    let product =
        U256::from(rate.mantissa().unsigned_abs()) * U256::from(amount.mantissa().unsigned_abs());
    let scale = rate.scale() + amount.scale() + 2;
    let ten = super::super::math::ten::checked;
    let max = U256::from(Decimal::MAX.mantissa().unsigned_abs());
    let unit = ten(scale)?;
    let (whole, remainder) = product.div_rem(unit);
    if whole > max || (whole == max && !remainder.is_zero()) {
        return None;
    }
    for output_scale in (0..=scale.min(Decimal::MAX_SCALE)).rev() {
        let denominator = ten(scale - output_scale)?;
        let (mut n, tail) = product.div_rem(denominator);
        let twice = tail + tail;
        if twice > denominator || (twice == denominator && n.bit(0)) {
            n += U256::from(1u8);
        }
        if n <= max {
            let signed = n.to::<u128>() as i128;
            let negative = amount.is_sign_negative() != rate.is_sign_negative();
            return Decimal::try_from_i128_with_scale(
                if negative { -signed } else { signed },
                output_scale,
            )
            .ok();
        }
    }
    None
}

/// Тикер монеты. Ошибок нет.
fn from_coin(names: &Names<'_>) -> String {
    names.coin.1.to_string()
}

/// Газ обмена в пуле шага, BNB. Ошибки: BadResponse.
fn gas_bnb(ctx: &Ctx, gas_wei: U256, h: &Hop) -> GatewayResult<Decimal> {
    num::to_decimal(
        gas_wei.saturating_mul(U256::from(h.usable.gas)),
        num::BNB_DECIMALS,
    )
    .ok_or_else(|| ctx.err(ErrorCode::BadResponse, "газ не помещается в Decimal"))
}

/// Полная комиссия пула в процентах для направления «токен входа → другой». Ошибки: NotConfigured (V2), BadResponse.
pub fn fee_for_input(
    ctx: &Ctx,
    e: &Entry,
    token_in: Address,
    input: U256,
) -> GatewayResult<Decimal> {
    if let Some(fee) = super::market_fees::by_volume(ctx, e, token_in, input) {
        return fee;
    }
    if let PoolState::DeltaSwap {
        reserve0,
        reserve1,
        fee,
    } = &e.pool.state
    {
        let (rin, rout) = if token_in == e.pool.token0 {
            (*reserve0, *reserve1)
        } else {
            (*reserve1, *reserve0)
        };
        let rate = super::super::math::deltaswap::rate(fee, rin, rout, input).ok_or_else(|| {
            ctx.err(
                ErrorCode::NoRoute,
                "DeltaSwap: объём не даёт торгуемую ликвидность",
            )
        })?;
        return Ok(Decimal::from(rate) / Decimal::TEN);
    }
    fee_pct(ctx, e, token_in)
}

pub fn fee_pct(ctx: &Ctx, e: &Entry, token_in: Address) -> GatewayResult<Decimal> {
    if let Some(fee) = super::market_fees::rate(ctx, e) {
        return fee;
    }
    let pips = |p: u32| Decimal::from(p) / Decimal::from(10_000u32);
    let zero_for_one = token_in == e.pool.token0;
    match (&e.pool.state, e.pool.kind) {
        (_, PoolKind::V2) => super::pool_quote::v2_fee_pct(ctx, e),
        (_, PoolKind::V3) => e
            .pool
            .fee_pips
            .map(pips)
            .ok_or_else(|| ctx.err(ErrorCode::BadResponse, "у пула V3 нет fee")),
        (
            PoolState::Cl {
                protocol_fee,
                lp_fee,
                ..
            }
            | PoolState::Bin {
                protocol_fee,
                lp_fee,
                ..
            },
            _,
        ) => Ok(pips(swap_fee(*protocol_fee, *lp_fee, zero_for_one))),
        // KyberSwap Elastic (решение 81): комиссия в feeUnits (FEE_UNITS = 100000 = 100%) → проценты = feeUnits / 1000.
        (PoolState::Elastic { fee_units, .. }, _) => {
            Ok(Decimal::from(*fee_units) / Decimal::from(1000u32))
        }
        // DODO PMM (решение 86b): комиссия пула = lpFeeRate + mtFeeRate (фикс-точка 18 знаков) — как querySell*
        // (DVMTrader.sol). Проценты = (lp + mt) / 1e18 · 100.
        (PoolState::Pmm(d), _) => {
            let rate = num::to_decimal(d.lp_fee_rate.saturating_add(d.mt_fee_rate), 18)
                .ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "комиссия DODO не помещается в Decimal",
                    )
                })?;
            Ok(rate * Decimal::ONE_HUNDRED)
        }
        // Solidly (Topaz v2, THENA V1; решения 80, 85): комиссия пула — числитель над 10000 (getFee) → проценты = fee/100
        // (одна комиссия на обе ветви stable/volatile; направление цены комиссию не меняет). Решение 273: по правилу
        // пула (math/solidly_fee.rs) — числитель над делителем; делитель (usdfi) → 100 / fee.
        // Решение 443: направленная комиссия (Camelot V2) — комиссия входа этого направления (fee1 — вход token1).
        (PoolState::Solidly { fee, fee1, .. }, _) => {
            let fee = solidly_fee::side(fee, fee1.as_ref(), zero_for_one);
            solidly_fee::pct(fee)
                .ok_or_else(|| ctx.err(ErrorCode::BadResponse, solidly_fee::no_pct(fee)))
        }
        // StableSwap (решение 122 F): комиссия — числитель над 10^10 (fee() пула) → проценты = fee / 10^8.
        // Решение 484: пул Wombat — haircutRate над 10^18 → проценты = haircut / 10^16 (комиссия за высокое покрытие —
        // только в расчёте обмена, math/wombat.rs: зависит от суммы).
        (PoolState::StableSwap(d), _) if d.wombat.is_some() => {
            let h = d.wombat.as_ref().map_or(U256::ZERO, |w| w.haircut);
            num::to_decimal(h, 16).ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "haircut Wombat не помещается в Decimal",
                )
            })
        }
        (PoolState::StableSwap(d), _) => num::to_decimal(d.fee, 8).ok_or_else(|| {
            ctx.err(
                ErrorCode::BadResponse,
                "комиссия StableSwap не помещается в Decimal",
            )
        }),
        // Crypto-пул Curve (решение 442): комиссия при текущих балансах — `_fee(xp)` пула над 10^10 → проценты = fee /
        // 10^8 (math/crypto_swap.rs fee; при обмене котировка считает её на балансах после обмена).
        (PoolState::Crypto(d), _) => crypto_swap::scaled(d, &d.balances)
            .and_then(|xp| crypto_swap::fee(d, &xp))
            .and_then(|f| num::to_decimal(f, 8))
            .ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "комиссия crypto-пула Curve не считается",
                )
            }),
        // TickBin (Maverick V2, решение 122 F): комиссия по направлению fee(tokenAIn), D18 (1e18 = 100%) → проценты =
        // fee / 1e16; tokenA = token0.
        (PoolState::TickBin(d), _) => {
            let fee = if zero_for_one { d.fee0_in } else { d.fee1_in };
            num::to_decimal(fee, 16).ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "комиссия Maverick V2 не помещается в Decimal",
                )
            })
        }
        // V2 с усилением (KyberSwap Classic DMM, решение 287): комиссия блока над 10^18 → проценты = fee / 10^16.
        (PoolState::AmpV2(d), _) => num::to_decimal(d.fee, 16).ok_or_else(|| {
            ctx.err(
                ErrorCode::BadResponse,
                "комиссия KyberSwap DMM не помещается в Decimal",
            )
        }),
        // Пул в общем хранилище (Balancer V2, решение 289): комиссия обмена пула над 10^18 → проценты = fee / 10^16.
        (PoolState::VaultPool(d), _) => num::to_decimal(d.fee, 16).ok_or_else(|| {
            ctx.err(
                ErrorCode::BadResponse,
                "комиссия Balancer не помещается в Decimal",
            )
        }),
        // Пара с фиктивными резервами (SmarDex, решение 288): комиссии feesLP + feesPool над 10^6 → проценты = сумма / 10^4.
        (PoolState::Fictive(d), _) => num::to_decimal(d.fees_lp.saturating_add(d.fees_pool), 4)
            .ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "комиссия SmarDex не помещается в Decimal",
                )
            }),
        // Бины с изменчивой комиссией (Liquidity Book V2.1, решение 290): полная комиссия активного бина на времени блока
        // чтения над 10^18 → проценты = fee / 10^16 (дальше по бинам изменчивая часть растёт — её считает котировка).
        (PoolState::LbBin(d), _) => super::super::math::lb_fee::active_fee(d)
            .and_then(|f| num::to_decimal(U256::from(f), 16))
            .ok_or_else(|| {
                ctx.err(
                    ErrorCode::BadResponse,
                    "комиссия Liquidity Book не считается",
                )
            }),
        // Ревью t189 (Н4, дефект до решения 404): Algebra (THENA Fusion, Algebra Integral; вид ядра Cl, состояние Algebra)
        // раньше падала в «состояние пула не того вида» — затраты маршрута и сигнал цикла с таким шагом не собирались.
        // Комиссия — та же, что берёт котировка (pool_quote.rs → math/swap_algebra.rs): globalState.fee в пипсах (1e-6);
        // решение 444: у направленных комиссий (Camelot V3) — комиссия стороны обмена (math/algebra_fee.rs).
        (PoolState::Algebra { fee, fee_otz, .. }, _) => {
            Ok(pips(algebra_fee::swap_fee(*fee, *fee_otz, zero_for_one)))
        }
        // PMM от оракула (WooFi, Metric, iZiSwap, Biswap V3): котировка — лесенка ответов квотера пула (pool_quote.rs,
        // quote/pmm_ladder.rs), квотер возвращает выход обмена — комиссия пула уже в нём; отдельной строки нет — 0
        // (строка затрат «в цене», in_price, — для прозрачности, в прибыль не вычитается).
        (PoolState::OraclePmm(_), _) => Ok(Decimal::ZERO),
        // Скважина Basin (решение 485): своей комиссии у скважины нет (Well.sol: выход задаёт только функция скважины).
        (PoolState::BasinWell(_), _) => Ok(Decimal::ZERO),
        // Пул Fluid DEX T1 (решение 440): комиссия обмена над 1e6 → проценты = fee / 1e4 (quote/fluid_depth.rs).
        (PoolState::SmartColDebt(d), _) => super::fluid_depth::fee_pct(d).ok_or_else(|| {
            ctx.err(
                ErrorCode::BadResponse,
                "комиссия Fluid не помещается в Decimal",
            )
        }),
        // Пул Shell Protocol Proteus (решение 486): вход и выход округляются на сумму / BASE_FEE — ≈ 2 · 100 / BASE_FEE %
        // (quote/shell_depth.rs); точная комиссия — в выходе котировки (math/proteus_swap.rs).
        (PoolState::Proteus(d), _) => super::shell_depth::fee_pct(d).ok_or_else(|| {
            ctx.err(
                ErrorCode::BadResponse,
                "BASE_FEE пула Shell не считается в проценты",
            )
        }),
        // Ekubo (решение 447): комиссия пула 0.64 (config, math/ekubo_config.rs) → проценты = fee · 100 / 2^64 (в 18
        // знаках); доплата MEVCapture — в выходе котировки (pool_quote.rs), отдельной строкой не идёт.
        (PoolState::Ekubo(d), _) => {
            let fee = U256::from(super::super::math::ekubo_config::fee(&d.config));
            let scaled = (fee * U256::from(10u8).pow(U256::from(20u8))) >> 64usize;
            num::to_decimal(scaled, 18)
                .ok_or_else(|| ctx.err(ErrorCode::BadResponse, "комиссия Ekubo не считается"))
        }
        _ => Err(ctx.err(ErrorCode::BadResponse, "состояние пула не того вида")),
    }
}

#[cfg(test)]
#[path = "steps_percent_tests.rs"]
mod percent_tests;
