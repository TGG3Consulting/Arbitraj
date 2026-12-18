//! Файл: venues/bsc_dex/quote/cycle_held.rs
//! Что делает: суд С-8-1 (Б1 review-8; проект 4.3 «База»: режим кошелька — база ∈ dex_dex.base_tokens И есть на
//! кошельке) — какие базы есть хотя бы у одного кошелька списка «DEX ↔ DEX» площадки (экран «Маппинг кошельков»,
//! решение 573): balanceOf базы > 0 у кошелька. Чтение — то же, что у плана цикла (quote/cycle_cost.rs quote с
//! кошельком: wallet/balances.rs token_units, адрес — wallet/signer.rs address окружения кошелька), раз на блок: память —
//! у прохода (cycle_wait.rs Memory.held, по номеру блока головы). Режим займа не читает (база — у кредитора).
//! Не прочитано (ключ не введён, кошельков нет, сбой узла) — вызывающий не ограничивает базы (как до суда), причина —
//! в итог прохода.
//! Кто вызывает: quote/cycle_scan_uni.rs; тесты (held_from — тот же разбор ответа, что у плана).
//! Настройки: список кошельков строки «DEX ↔ DEX» площадки (settings/accounts list_at).
//!
//! ERC-20 balanceOf — https://eips.ethereum.org/EIPS/eip-20 .

use std::collections::HashSet;

use alloy_primitives::{Address, U256};

use crate::settings::accounts::ROW_DEX_DEX;

use super::super::wallet::{balances, signer};
use super::Quoting;

/// Что делает: базы, которые есть у кошельков (balanceOf > 0) — из пар (база, единицы). Ошибок нет.
pub fn held_from(answers: impl IntoIterator<Item = (Address, U256)>) -> HashSet<Address> {
    answers.into_iter().filter(|(_, u)| !u.is_zero()).map(|(t, _)| t).collect()
}

/// Что делает: базы `bases`, которые есть хотя бы у одного кошелька списка (см. шапку). Ошибки (текст): кошельков в
/// списке нет, ключ кошелька (секреты), узел.
pub async fn read(q: &Quoting, bases: &[Address]) -> Result<HashSet<Address>, String> {
    let list = q.ctx.settings.accounts().list_at(ROW_DEX_DEX, q.ctx.place.id);
    if list.is_empty() {
        return Err("в списке кошельков «DEX ↔ DEX» нет кошелька".into());
    }
    let mut answers = Vec::new();
    for id in list {
        let mut c = q.ctx.clone();
        c.account = Some(id);
        let w = signer::address(&c).map_err(|e| e.message)?;
        for &b in bases {
            answers.push((b, balances::token_units(&c, b, w).await.map_err(|e| e.message)?));
        }
    }
    Ok(held_from(answers))
}
