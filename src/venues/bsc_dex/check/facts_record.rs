//! Файл: venues/bsc_dex/check/facts_record.rs
//! Что делает: решение 583 (часть A; суд Б1, Б4; владелец 3 — «обновлять по мере работы») — свежая проба пула в память и
//! на диск, и Disk-факты в проходе монеты.
//! - ok / gone: каждая свежая проба (первый проход, «Перепроверить», полный проход, приоритет B) ставит origin Probe (и Ok,
//!   и откат — И1: подъём её не перетрёт), снимает поднятый Disk-факт пула и — при заданной check.facts_max_age_s
//!   (Disk::on; решение 631: и у рынка, и у вселенной — один признак) — кладёт факт писателю (check/facts_writer.rs); помеха узла и настройка факт не меняют (автомат §3).
//! - reverted: откат пробы — в память и на диск одной правкой; опоздавший (check/newest.rs) — никуда;
//! - gas: газ перевода токена — вид token_gas.
//! - settle: Disk-факты пулов, пропущенных в первой проверке монеты (facts_use.rs skip), после свежих проб: свежий откат
//!   или налог выше (Acc::conflicts) — Disk-факты монеты снимаются (origin None, счётчик «снято»), их пулы пробуются сейчас,
//!   вердикт только по свежим (Б1). То же, если продажу не доказал ни один факт — ни свежий, ни с диска (решение 615, 583-Н):
//!   отказ монете («не прошла», чёрный список) по одному диску не ставится. Иначе их входы — ровно входы последней свежей пробы (И4), checked_at — самое старое at.
//!
//! Кто вызывает: check/taxes_one.rs (ok, reverted), check/taxes.rs (settle).
//! От чего зависит: check/facts_disk.rs, check/facts_use.rs, check/facts_writer.rs, check/state.rs, check/tax_progress.rs.
//! Настройки: нет (включение — Disk::on, ставит tax_cycle.rs по check.facts_max_age_s).

use std::sync::Arc;
use std::time::Instant;

use alloy_primitives::{Address, B256, U256};
use chrono::{DateTime, Utc};

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::pools::registry::Entry;
use super::facts_disk::{self, Fact, Out, Taxes, TokenGas};
use super::facts_use::{Acc, Origin};
use super::probe::Measured;
use super::state::{Checks, PoolFacts, PoolTaxes};
use super::tax_progress::Pool;

/// Свежая проба прошла: (замер, налоги пула, одна акция, причина неизмеренной продажи); (блок, начало пробы). И газ
/// перевода монеты. За это время записана проба, начатая позже, — ничего (решение 631). Ошибок нет.
pub fn ok(
    ctx: &Ctx,
    checks: &Checks,
    e: &Entry,
    (m, taxes, single, miss): (&Measured, Option<&PoolTaxes>, bool, Option<(bool, String)>),
    at: (u64, Instant),
) {
    let wrap = match &checks.pool_arc(&e.pool.reference).wrap_gas {
        Some(Ok(w)) => Some(*w),
        _ => None,
    };
    let out = Out::Ok {
        gas_buy: m.gas_buy,
        gas_approve_buy: m.gas_approve_buy,
        gas_sell: m.gas_sell.map(|g| g.0),
        gas_approve_sell: m.gas_sell.map(|g| g.1),
        wrap,
        taxes: taxes.map(Taxes::of),
        single,
        miss,
    };
    if put(ctx, checks, e, out, at) {
        gas(checks, e.coin, m.gas_transfer);
    }
}

/// Свежая проба откатилась (unmeasured = false) или налоги пула не измерены (решение 280). Принимает: (вид, текст).
/// Ошибок нет.
pub fn gone(ctx: &Ctx, checks: &Checks, e: &Entry, (unmeasured, text): (bool, String), block: u64) {
    put(ctx, checks, e, Out::Gone { unmeasured, text }, (block, Instant::now()));
}

/// Откат пробы, начатой в `start`: факты пула (probe_fail.rs revert) и диск (gone). Принимает: как gone; (блок, начало).
/// Опоздавший — ничего (решение 631). Ошибок нет.
pub fn reverted(ctx: &Ctx, checks: &Checks, e: &Entry, (unmeasured, text): (bool, String), (block, start): (u64, Instant)) {
    let origin = origin(checks, block);
    if checks.probed(&e.pool.reference, start, |f| super::probe_fail::revert(f, &text, block, origin)) {
        put(ctx, checks, e, Out::Gone { unmeasured, text }, (block, start));
    }
}

/// Газ перевода токена — писателю (площадка с настройкой). Ошибок нет.
fn gas(checks: &Checks, token: Address, gas: u64) {
    let disk = checks.facts();
    if disk.on() {
        disk.writer.put_gas(token, TokenGas { v: facts_disk::FORMAT, at: Utc::now(), gas });
    }
}

/// Решение 583 (М2): origin свежей пробы для той же правки, что газ и налоги (taxes_one.rs): Probe — у площадки с
/// настройкой (Disk::on); без неё — None (факты в памяти побайтно как раньше, И9). Ошибок нет.
pub fn origin(checks: &Checks, block: u64) -> Option<Origin> {
    checks.facts().on().then(|| Origin::Probe { at: Utc::now(), block })
}

/// Снятие поднятого факта и отметки яруса 0 (stale) монеты, писатель. Опоздавшая проба — ничего (false). Ошибок нет.
fn put(ctx: &Ctx, checks: &Checks, e: &Entry, out: Out, (block, start): (u64, Instant)) -> bool {
    let (r, at) = (&e.pool.reference, Utc::now());
    let disk = checks.facts();
    let fact = disk.on().then(|| {
        let mut id = facts_disk::ident(ctx, e);
        id.hashes = facts_disk::hashed(e, &id).into_iter().map(|a| (a, B256::ZERO)).collect();
        Fact { v: facts_disk::FORMAT, at, block, id, out }
    });
    // Сверка «не опоздала ли» и запись — под одним замком (решение 631): между итогом в памяти и диском бывает ожидание узла.
    disk.newest.pool(r, start, || {
        disk.forget(r);
        disk.stale.lock().unwrap_or_else(|x| x.into_inner()).remove(&e.coin);
        if let Some(f) = fact {
            disk.writer.put(r.clone(), f);
        }
    })
}

/// Решение 615 (583-Н): налог продажи не измерен ни свежей пробой, ни Disk-фактом (pool_taxes.rs coin дал бы None) — вердикт
/// по этим входам был бы отказом или ожиданием. Принимает: свежие входы, Disk-факты. Ошибок нет.
fn unproven(acc: &Acc, disk: &[Arc<Fact>]) -> bool {
    let fresh = acc.measured.iter().chain(&acc.single).any(|t| t.sell_pct.is_some());
    let kept = disk.iter().any(|f| matches!(&f.out, Out::Ok { taxes: Some(t), .. } if t.sell_pct.is_some()));
    !fresh && !kept
}

/// Disk-факты пропущенных пулов после свежих проб (см. шапку). Принимает: пробу монеты, пулы, (индекс пула, факт), входы.
/// Возвращает: самое старое at взятых Disk-фактов (None — не взято). Ошибки: как у пробы пула (узел).
pub async fn settle(
    one: &super::taxes_one::One<'_>,
    pools: &[(Entry, Option<U256>)],
    used: Vec<(usize, Arc<Fact>)>,
    acc: &mut Acc,
) -> GatewayResult<Option<DateTime<Utc>>> {
    if used.is_empty() {
        return Ok(None);
    }
    let (checks, prog) = (one.checks, one.checks.progress());
    let facts: Vec<Arc<Fact>> = used.iter().map(|(_, f)| f.clone()).collect();
    if acc.conflicts(&facts) || unproven(acc, &facts) {
        // Сначала снимаются ВСЕ факты монеты, потом пробы: ошибка узла на первой пробе (`?`) не оставит факты остальных.
        checks.facts().forget_gas(&one.coin);
        for (i, _) in &used {
            drop_disk(checks, &pools[*i].0.pool.reference);
            prog.pool(Pool::Dropped);
        }
        for (i, _) in &used {
            let (e, fit) = &pools[*i];
            one.run(e, fit, acc).await?;
        }
        return Ok(None);
    }
    for (i, f) in &used {
        acc.add(&f.out, pools[*i].0.family.title); // счётчик «с диска» — при подъёме (facts_restore.rs adopt)
    }
    Ok(facts.iter().map(|f| f.at).min())
}

/// Подъём факта в факты памяти под замком писателя (И1): у пула со свежей пробой (origin Probe) — ничего. Возвращает:
/// поднят ли. Ошибок нет.
pub fn restore_one(f: &mut PoolFacts, out: &Out, origin: Origin) -> bool {
    if matches!(f.origin, Some(Origin::Probe { .. })) {
        return false;
    }
    apply(f, out, origin);
    true
}

/// Факт с диска — в факты памяти (газ, налоги, обёртка, origin Disk). Ошибок нет.
fn apply(f: &mut PoolFacts, out: &Out, origin: Origin) {
    match out {
        Out::Ok { gas_buy, gas_approve_buy, gas_sell, gas_approve_sell, wrap, taxes, .. } => {
            f.gas_buy = Some(*gas_buy);
            f.gas_approve_buy = Some(*gas_approve_buy);
            f.gas_sell = *gas_sell;
            f.gas_approve_sell = *gas_approve_sell;
            (f.taxes, f.probe_fail) = (taxes.as_ref().map(|t| t.to_mem()), None);
            if let Some(w) = wrap {
                f.wrap_gas = Some(Ok(*w));
            }
        }
        // Решение 597: откат с диска — причина без счёта (check/probe_fail.rs).
        Out::Gone { text, .. } => (f.taxes, f.probe_fail) = (None, Some(super::probe_fail::disk(text, origin))),
    }
    f.origin = Some(origin);
}

/// Б1 (критика реализации): Disk-факт пула снят (свежий откат или налог выше у монеты; настройку сняли — R11) — газ,
/// налоги и газ обёртки с диска сбрасываются вместе с origin: до свежей пробы пул не в котировке и не в отборе. Факт не
/// с диска (origin не Disk) не трогается. Ошибок нет.
pub fn drop_disk(checks: &Checks, r: &crate::core::types::PoolRef) {
    checks.facts().forget(r);
    checks.update_pool_if(r, |f| {
        if !matches!(f.origin, Some(Origin::Disk { .. })) {
            return false;
        }
        (f.gas_buy, f.gas_sell, f.gas_approve_buy, f.gas_approve_sell) = (None, None, None, None);
        (f.taxes, f.wrap_gas, f.origin, f.probe_fail) = (None, None, None, None);
        true
    });
}
