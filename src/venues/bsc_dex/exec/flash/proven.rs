//! Файл: venues/bsc_dex/exec/flash/proven.rs
//! Что делает: решение 579, этап 4 (суд 23.12, З-1 критики записей) — ЕДИНСТВЕННЫЙ отбор кредиторов займа «принят записью
//! живой симуляции» для сигнала (quote/cycle_bases.rs), котировки (quote/cycle_loan.rs) и сделки (exec/cycle_flash.rs):
//! book — книга займа (quote/flash_book.rs), где строка не принятого кредитора заменена причиной «кредитор не принят
//! записью», поэтому «доступно» и выбор (flash_pick.rs pick) его уже не видят. Раньше о приёме знала только сделка:
//! котировка брала кредитора (Morpho на BSC), а сделка потом отказывала. Чьей версией судить (scope):
//! - сделка и кошелёк с допущенным заёмщиком — версия его исполнителя (version);
//! - сигнал (общий на все кошельки) — версии допущенных заёмщиков кошельков строки «DEX ↔ DEX»: принят хотя бы для одной;
//! - развёрнутого заёмщика ещё нет — сигнал и котировка не отсеиваются (как до этого правила; сделки займа нет).
//!
//! Записи вшиты в сборку и не меняются — разбираются один раз (deploy_gate.rs embedded), горячий путь — сравнение строк.
//! Кто вызывает: quote/{cycle_bases, cycle_loan}.rs, exec/cycle_flash.rs, venue_lenders.rs (note), venue.rs (refusal — выбор
//! кошелька ядром, core/cycle_loan_wallet.rs), тесты.
//! От чего зависит: exec/flash/{deploy_gate, code, mod}.rs, exec/executor/{code, live_proof}.rs, quote/flash_book.rs,
//! settings/accounts (list_at, flash_admitted).
//! Настройки: dex.executor_deploy_version, dex.evm_chain_id [площадка DEX] — только чтение.

use alloy_primitives::Address;

use crate::gateway::errors::GatewayResult;
use crate::settings::accounts::ROW_DEX_DEX;

use super::super::super::ctx::Ctx;
use super::super::super::quote::flash_book::{self, Row};
use super::super::executor::code::{self as exec_code, Version};
use super::super::executor::live_proof;
use super::{Lender, code, deploy_gate};

/// Причина у строки книги (котировка, сигнал, отказ сделки, «Проверить подключение»).
pub const WHY: &str = "кредитор не принят записью";

/// Что делает: версия исполнителя для суда (М2 критики — одна у сделки и экрана): у кошелька окружения есть допущенный
/// заёмщик — его; нет — dex.executor_deploy_version. None — версия не известна. Ошибок нет.
fn version(ctx: &Ctx) -> Option<Version> {
    match ctx.borrower() {
        Some(b) => b.2,
        None => exec_code::deploy_version(ctx).ok(),
    }
}

/// Что делает: версии, которыми судится книга (см. шапку). Принимает: окружение, сделка ли это. Возвращает: None —
/// развёрнутого заёмщика ещё нет, не отсеивать; список (в том числе пустой: версия не известна) — отсеивать. Ошибок нет.
fn scope(ctx: &Ctx, live: bool) -> Option<Vec<Version>> {
    if live || ctx.borrower().is_some() {
        return Some(version(ctx).into_iter().collect());
    }
    let acc = ctx.settings.accounts();
    let found: Vec<Option<Version>> = acc
        .list_at(ROW_DEX_DEX, ctx.place.id)
        .iter()
        .filter_map(|id| {
            acc.flash_admitted(ctx.place.id, Some(id), |f| f.map(|f| f.version.as_deref().and_then(Version::parse)))
        })
        .collect();
    (!found.is_empty()).then(|| found.into_iter().flatten().collect())
}

/// Что делает: принят ли кредитор вшитыми записями сети окружения для версии v. Ошибок нет: сеть не известна — нет.
fn accepted(ctx: &Ctx, label: &str, v: Version) -> bool {
    let (Some(chain), Some(sha)) = (live_proof::chain_of(ctx), code::runtime_sha256()) else { return false };
    deploy_gate::proven(deploy_gate::embedded(), chain, sha, v, label)
}

/// Что делает: почему займ у кредитора `label` («вид адрес») кошельком окружения не пойдёт — то же правило, что у сделки
/// (book, live): версия его заёмщика. Кто спрашивает — ядро при выборе кошелька (Venue::lender_refusal). None — принят.
pub fn refusal(ctx: &Ctx, label: &str) -> Option<String> {
    (!version(ctx).is_some_and(|v| accepted(ctx, label, v))).then(|| WHY.to_string())
}

/// Что делает: отметить в книге не принятых (см. шапку). Принимает: окружение, книгу, сделка ли это. Ошибок нет.
pub fn mark(ctx: &Ctx, rows: &mut [Row], live: bool) {
    let Some(versions) = scope(ctx, live) else { return };
    for (l, o) in rows {
        if o.is_ok() && !versions.iter().any(|v| accepted(ctx, &l.label(), *v)) {
            *o = Err(WHY.into());
        }
    }
}

/// Что делает: книга займа только с принятыми кредиторами (см. шапку). Принимает: окружение, кредиторов, токен, блок,
/// сделка ли это (live — версия известна всегда, «как раньше» не бывает). Ошибки: как flash_book::read.
pub async fn book(ctx: &Ctx, lenders: &[Lender], token: Address, block: u64, live: bool) -> GatewayResult<Vec<Row>> {
    let mut rows = flash_book::read(ctx, lenders, token, block).await?;
    mark(ctx, &mut rows, live);
    Ok(rows)
}

/// Что делает: та же книга (live = нет) из памяти, если все строки прочитаны на блоке `block` (решение 630: готовый
/// ответ не ждёт чужое чтение). None — читать (book). Ошибок нет.
pub fn ready(ctx: &Ctx, lenders: &[Lender], token: Address, block: u64) -> Option<Vec<Row>> {
    let mut rows = flash_book::known(ctx, lenders, token, block)?;
    mark(ctx, &mut rows, false);
    Some(rows)
}

/// Что делает: все строки книги, у которых было бы предложение, не приняты записью — для причины в итоге прохода.
/// Принимает: книгу. Возвращает: подписи не принятых (пусто — таких нет). Ошибок нет.
pub fn refused(rows: &[Row]) -> Vec<String> {
    rows.iter().filter(|(_, o)| o.as_ref().is_err_and(|w| w == WHY)).map(|(l, _)| l.label()).collect()
}

/// Что делает: строка «Проверить подключение» кредиторов (venue_lenders.rs): принят ли кредитор записью сети для
/// version(). Принимает: окружение, кредитора. Ошибок нет.
pub fn note(ctx: &Ctx, l: &Lender) -> String {
    if refusal(ctx, &l.label()).is_none() {
        "; запись живой симуляции: принят — займы у него идут".into()
    } else {
        format!("; {WHY} живой симуляции (или записи нет) — займов у него нет (scripts/record_flash_sim.py)")
    }
}
