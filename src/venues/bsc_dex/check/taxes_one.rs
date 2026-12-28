//! Файл: venues/bsc_dex/check/taxes_one.rs
//! Что делает: проба налогов ОДНОГО пула монеты и её входы вердикта (вынесено из check/taxes.rs run без изменений логики —
//! решение 583, часть A: тот же шаг нужен второй раз, когда свежая проба сняла Disk-факты монеты, суд Б1). Сумма пробы
//! (промежуточная монета — решение 52, мелкий пул — решение 393), источник встречного токена, проба (check/probe.rs),
//! газ и налоги пула в память (решение 146), газ обёртки (решение 62); итог — во входы вердикта (facts_use.rs Acc) и
//! счётчики хода (check/tax_progress.rs). Решение 583 (A): свежий итог (Ok или откат) — в память с origin Probe и на диск
//! (check/facts_record.rs); помеха и настройка факт не меняют.
//! Кто вызывает: check/taxes.rs.
//! От чего зависит: check/probe.rs, check/probe_fail.rs, check/pool_taxes.rs, check/native_probe.rs, check/taxes_util.rs, check/facts_record.rs,
//! quote/rate_uni.rs, quote/select.rs, pools/registry.rs, tokens.rs, node/heads.rs.
//! Настройки: как check/taxes.rs (через probe.rs и вызываемые).

use alloy_primitives::{Address, U256};

use crate::core::types::PoolRef;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::heads::Heads;
use super::super::pools::registry::{Entry, Registry};
use super::super::quote::{rate_uni, select, v2_pair_quote};
use super::super::tokens::Tokens;
use super::facts_record;
use super::facts_use::Acc;
use super::pool_taxes;
use super::state::Checks;
use super::tax_progress::Pool;
use super::taxes_util::{Sources, whole_source};
use super::{native_probe, probe, probe_fail, source_uni};

/// Окружение пробы монеты (одно на монету).
pub struct One<'a> {
    pub ctx: &'a Ctx,
    pub reg: &'a Registry,
    pub checks: &'a Checks,
    pub tokens: &'a Tokens,
    pub sources: &'a Sources,
    pub coin: Address,
    pub usdt: Address,
    pub heads: &'a Heads,
    pub wallet: Address,
    pub probe: U256,
    pub usdt_dec: u8,
}

impl One<'_> {
    /// Проба пула `e` на сумме `fit` (None — check.probe_usdt), входы — в `acc`. Ошибки: узел (decimals) — как раньше.
    pub async fn run(&self, e: &Entry, fit: &Option<U256>, acc: &mut Acc) -> GatewayResult<()> {
        let (ctx, reg, checks, tokens) = (self.ctx, self.reg, self.checks, self.tokens);
        let (sources, coin, usdt, heads, wallet, probe, usdt_dec) =
            (self.sources, self.coin, self.usdt, self.heads, self.wallet, self.probe, self.usdt_dec);
        let start = std::time::Instant::now(); // решение 631: опоздавшая проба не пишется (check/newest.rs)
        let block = heads.latest().map_or(0, |h| h.number);
        let exclude = match e.pool.reference {
            PoolRef::Contract(a) => Some(a),
            PoolRef::Member { contract, .. } => Some(contract),
            // Решение 295: пара многомонетного пула — исключается контракт пула.
            PoolRef::Multi { contract, .. } => Some(contract),
            PoolRef::Singleton { .. } => None,
        };
        // Пул с промежуточной монетой (решение 52): сумма пробы — в ней, по живому пулу «промежуточная — USDT».
        // Решение 393: мелкий пул — сумма, на которой пробный круг проходит (taxes_util.rs probe_pools).
        let amount = match fit {
            Some(a) => *a,
            None => match rate_uni::probe(ctx, reg, usdt, e.usdt, probe) {
                Ok(a) => a,
                Err(err) => {
                    acc.env.push(format!("{}: {}", e.family.title, err.message));
                    return Ok(());
                }
            },
        };
        let deep = |x: &Entry| {
            let any = select::Need::Any;
            whole_source(checks, e.usdt, x)
                && matches!(
                    select::deep_side(ctx, reg, tokens, x, usdt_dec, any),
                    Ok(None)
                )
        };
        let source = match if super::loan_probe::lent(e) {
            super::loan_probe::pick(ctx, reg, sources, e, wallet, exclude, amount, deep).await
        } else if super::market_probe::Market::wallet_funded(ctx, e) {
            Ok(Some(wallet))
        } else {
            source_uni::pick(ctx, reg, sources, e.usdt, exclude, amount, deep).await
        } {
            Ok(Some(s)) => s,
            Ok(None) if super::registered_v3::configured(ctx, e) => wallet,
            Ok(None) => {
                acc.env.push(format!(
                    "{}: нет другого пула с {amount} единиц {} для пробы",
                    e.family.title, e.usdt
                ));
                return Ok(());
            }
            Err(err) => {
                acc.env.push(format!("{}: {}", e.family.title, err.message));
                return Ok(());
            }
        };
        // Решение 393 (ревью t178, Н3): порог крошечного выхода — только у мелкого пула; у глубокого — как раньше.
        let min = match fit {
            Some(_) => match super::super::quote::side_fit::min_units(ctx) {
                Ok(m) => Some(m),
                Err(err) => {
                    acc.config.push((err.message, err.setting));
                    return Ok(());
                }
            },
            None => None,
        };
        let single_share = super::super::quote::brokerbot_size::trip(e, amount)
            .is_some_and(|p| p.amount == amount);
        let funding = super::brokerbot_funding::Funding {
            source,
            reg,
            usdt,
            budget: probe,
        };
        // Решение 583 (C): итог пробы пула — в счётчики хода (check/tax_progress.rs).
        let prog = checks.progress();
        if !std::mem::replace(&mut acc.probed, true) {
            prog.try_coin();
        }
        // Решение 597: метка «нет пути исполнения» — рядом с ошибкой пробы (check/probe_fail.rs).
        let (got, path) = probe_fail::watch(Box::pin(probe::run(ctx, e, funding, wallet, amount, heads, min))).await;
        match got {
            Ok(Ok(m)) => {
                prog.pool(Pool::Ok);
                let dec = (tokens.decimals(ctx, e.coin), tokens.decimals(ctx, e.usdt));
                let coin_dec = dec.0.await?;
                let mut pt = pool_taxes::percent(&m, coin_dec, dec.1.await?);
                if single_share {
                    if coin_dec != 0 || !super::brokerbot_probe::one_paid(&m) {
                        pt = None;
                    }
                    if let Some(t) = pt.as_mut() {
                        t.one_share_only = true;
                    }
                }
                // Решение 583 (М2): origin Probe — той же правкой, что газ и налоги (одно поколение, без окна R1).
                let origin = facts_record::origin(checks, block);
                let wrote = checks.probed(&e.pool.reference, start, |f| {
                    (f.origin, f.probe_fail) = (origin.or(f.origin), None);
                    f.gas_buy = Some(m.gas_buy);
                    f.gas_approve_buy = Some(m.gas_approve_buy);
                    f.gas_sell = m.gas_sell.map(|g| g.0);
                    f.gas_approve_sell = m.gas_sell.map(|g| g.1);
                    f.taxes = pt.clone();
                });
                if wrote {
                    checks.set_transfer_gas(coin, m.gas_transfer);
                    // Нативная монета BNB (решение 62): газ WRAP/UNWRAP и нативного перевода.
                    native_probe::after(ctx, checks, e, (source, wallet, start), amount, heads, &m).await;
                    // Решение 583 (A): свежая проба — в память (origin Probe) и на диск (check/facts_record.rs).
                    let miss = pt.as_ref().filter(|t| t.sell_pct.is_none()).map(|_| pool_taxes::miss(&m, e.family.title));
                    facts_record::ok(ctx, checks, e, (&m, pt.as_ref(), single_share, miss), (block, start));
                }
                match pt {
                    Some(t) => {
                        if t.sell_pct.is_none() {
                            acc.misses.push(pool_taxes::miss(&m, e.family.title));
                        }
                        if single_share {
                            acc.single.push(t);
                        } else {
                            acc.measured.push(t);
                        }
                    }
                    None => acc.zero = true,
                }
            }
            // Пробный обмен в пуле откатился — прежние налоги пула больше не действуют (пул в котировку не идёт).
            Ok(Err(why)) => {
                prog.pool(Pool::Failed);
                facts_record::reverted(ctx, checks, e, (false, why.to_string()), (block, start));
                acc.failed.push(format!("{}: {why}", e.family.title))
            }
            Err(err) if err.code == ErrorCode::NotConfigured => {
                prog.pool(Pool::Config);
                acc.config.push((err.message, err.setting))
            }
            // Решение 280: V2-форк без роутера — пара отклонила покупку через исполнитель: налоги ПУЛА не измерены (пул
            // в маршрут не идёт, решение 146); монета ни «не прошла», ни помеха — вердикт по остальным пулам.
            Err(err) if err.code == ErrorCode::SwapReverted && v2_pair_quote::on(e) => {
                prog.pool(Pool::Unmeasured);
                facts_record::reverted(ctx, checks, e, (true, err.message.clone()), (block, start));
                acc.unmeasured.push(err.message)
            }
            Err(err) => {
                prog.pool(Pool::Env);
                if let Some(x) = path {
                    let late = checks.facts().newest.late(&e.pool.reference, start);
                    checks.update_pool_if(&e.pool.reference, |f| !late && probe_fail::no_path(f, &err.message, block, x));
                }
                acc.env.push(format!("{}: {}", e.family.title, err.message))
            }
        }
        Ok(())
    }
}
