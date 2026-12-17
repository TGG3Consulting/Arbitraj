//! Файл: venues/bsc_dex/check/pass_flash.rs
//! Что делает: решение 566 (проект 4.9 «Пробы пулов», решение 401) — пары «исполнитель — владелец» для пробы пулов
//! менеджера (check/pass_cycle.rs): исполнитель кошелька v3+ (владелец — сам кошелёк, как раньше) и исполнитель
//! допущенного заёмщика FlashCycle кошелька (владелец — заёмщик: проба идёт от его адреса, факты pool_pass пишутся по
//! адресу исполнителя заёмщика — тот же ключ pool_pass::kind, по нему считает допуск pool_gate при exec_info заёмщика).
//! Кошельков с заёмщиком нет — пары прежние (поведение пробы не меняется).
//! Кто вызывает: check/pass_cycle.rs (executors, pool).
//! От чего зависит: exec/executor/{pool_pass, code}.rs, exec/flash/mod.rs (Ctx::borrower), settings/accounts.
//! Настройки: нет.

use alloy_primitives::Address;

use crate::settings::accounts::Wallet;

use super::super::ctx::Ctx;
use super::super::exec::executor::code::Version;
use super::super::exec::executor::pool_pass;

/// Пара пробы: кошелёк, исполнитель, его версия, владелец (None — сам кошелёк).
pub type Pair = (Wallet, Address, Option<Version>, Option<Address>);

/// Что делает: пары пробы кошельков площадки окружения (см. шапку). Ошибок нет.
pub fn pairs(ctx: &Ctx) -> Vec<Pair> {
    let mut out = Vec::new();
    for w in ctx.settings.accounts().wallets_at(ctx.place.id) {
        if let Some(x) = pool_pass::v3(&w) {
            out.push((w.clone(), x, w.executor_version.as_deref().and_then(Version::parse), None));
        }
        if let Some((b, x, v)) = ctx.with_account(&w.id).borrower() {
            out.push((w, x, v, Some(b)));
        }
    }
    out
}
