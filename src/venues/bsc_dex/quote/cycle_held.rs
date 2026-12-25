//! Файл: venues/bsc_dex/quote/cycle_held.rs
//! Что делает: суды С-8-1 (Б1), С-8-2 (Н-1, Н-2; проект 4.3 «База»: режим кошелька — база ∈ dex_dex.base_tokens И есть
//! на кошельке) — какие базы есть хотя бы у одного кошелька списка «DEX ↔ DEX» площадки (экран «Маппинг кошельков»,
//! решение 573): balanceOf базы > 0.
//! - Чтение — ОДНОЙ пачкой Multicall3 за проход (Н-1): balanceOf(адрес кошелька) каждой базы у каждого проверяемого
//!   кошелька (адрес — wallet/signer.rs address окружения кошелька, как у плана); разбор ответа — тот же ERC-20
//!   balanceOf, что у плана (wallet/balances.rs token_units). Раз на блок: память — у прохода (cycle_wait.rs
//!   Memory.held, по номеру блока головы).
//! - Проверять нечего — не читать (Н-1): кошельков в списке нет или у всех допущен заёмщик (им только сигналы займа,
//!   З3) — Ok(None), базы режима кошелька не ограничиваются (кошелька режима кошелька всё равно нет).
//! - Сбойный кошелёк (ключ не введён) и сбойная пара «кошелёк, база» (откат, ответ не по ABI) пропускаются (Н-2,
//!   П2-1); не прочитан ни один кошелёк — Err (базы без единого ответа названы в причине):
//!   вселенная не готова считать (universe_ready.rs) — проход циклов прежним путём по рынку, запись на переход.
//!
//! Кто вызывает: quote/cycle_scan_uni.rs, venue_scan.rs (refresh — до решения «готова»), universe_ready.rs (why).
//! От чего зависит: wallet/signer.rs, pools/universe_enum.rs (aggregate), node/abi.rs (IERC20), settings/accounts.
//! Настройки: список кошельков строки «DEX ↔ DEX» площадки, dex.multicall3, dex_dex.base_tokens [bsc_dex].
//! Решение 579, этап 3 (A1): к базам чтения — токены кассы (place_cash.rs held).
//!
//! ERC-20 balanceOf — https://eips.ethereum.org/EIPS/eip-20 ; Multicall3 aggregate3 — https://github.com/mds1/multicall3 .

use std::collections::HashSet;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use crate::settings::accounts::ROW_DEX_DEX;

use super::super::node::abi::IERC20;
use super::super::pools::universe_enum::{Answer, aggregate};
use super::super::wallet::signer;
use super::Quoting;
use super::cycle_wait::Memory;

/// Итог чтения: None — проверять нечего; Some — базы на кошельках; Err — не прочитан ни один проверяемый кошелёк.
pub type Held = Result<Option<HashSet<Address>>, String>;

/// Что делает: базы, которые есть у кошельков (balanceOf > 0) — из пар (база, единицы). Ошибок нет.
pub fn held_from(answers: impl IntoIterator<Item = (Address, U256)>) -> HashSet<Address> {
    answers.into_iter().filter(|(_, u)| !u.is_zero()).map(|(t, _)| t).collect()
}

/// Что делает: разбор пачки по кошелькам (Н-2; суд С-8-5, П2-1): сбой пары (кошелёк, база) пропускает только эту пару;
/// кошелёк прочитан, если разобран хоть один его ответ. Принимает: базы, ответы (кошелёк за кошельком). Возвращает:
/// (базы на кошельках, прочитано кошельков, базы без единого разобранного ответа). Ошибок нет.
pub fn by_wallet(bases: &[Address], got: &[Answer]) -> (HashSet<Address>, usize, Vec<Address>) {
    let (mut out, mut read) = (HashSet::new(), 0);
    let mut ok_base: HashSet<Address> = HashSet::new();
    for w in got.chunks(bases.len().max(1)) {
        let mut any = false;
        for (b, a) in bases.iter().zip(w) {
            if let Some(u) = a.as_ref().ok().and_then(|x| IERC20::balanceOfCall::abi_decode_returns(x).ok()) {
                any = true;
                ok_base.insert(*b);
                out.extend(held_from([(*b, u)]));
            }
        }
        read += usize::from(any);
    }
    let bad = bases.iter().copied().filter(|b| !ok_base.contains(b)).collect();
    (out, read, bad)
}

/// Решение 668: у каждого кошелька строки «DEX ↔ DEX» допущен заёмщик — своими деньгами круг никто не исполнит, режим
/// кошелька не считается. Кошельков нет — нет (считается, как раньше). Ошибок нет.
pub fn loan_only(ctx: &super::super::ctx::Ctx) -> bool {
    let acc = ctx.settings.accounts();
    let list = acc.list_at(ROW_DEX_DEX, ctx.place.id);
    !list.is_empty() && list.iter().all(|id| acc.flash_admitted(ctx.place.id, Some(id), |f| f.is_some()))
}

/// Что делает: чтение (см. шапку). Принимает: котировку вселенной, базы. Возвращает: Held. Ошибок нет (Err — в Held).
pub async fn read(q: &Quoting, bases: &[Address]) -> Held {
    let ctx = &q.ctx;
    let acc = ctx.settings.accounts();
    let list: Vec<String> = acc
        .list_at(ROW_DEX_DEX, ctx.place.id)
        .into_iter()
        .filter(|id| !acc.flash_admitted(ctx.place.id, Some(id), |f| f.is_some()))
        .collect();
    if list.is_empty() || bases.is_empty() {
        return Ok(None);
    }
    let mut owners = Vec::new();
    let mut why = Vec::new();
    for id in list {
        let mut c = ctx.clone();
        c.account = Some(id.clone());
        match signer::address(&c) {
            Ok(a) => owners.push(a),
            Err(e) => why.push(format!("{id}: {}", e.message)),
        }
    }
    let calls: Vec<(Address, Bytes)> = owners
        .iter()
        .flat_map(|o| bases.iter().map(move |b| (*b, Bytes::from(IERC20::balanceOfCall { owner: *o }.abi_encode()))))
        .collect();
    let mc = ctx.addr("dex.multicall3").map_err(|e| e.message)?;
    let got = if calls.is_empty() { Vec::new() } else { aggregate(ctx, mc, &calls).await.map_err(|e| e.message)? };
    let (held, n, bad) = by_wallet(bases, &got);
    if !bad.is_empty() && !owners.is_empty() {
        why.push(format!("базы без ответа balanceOf ни у одного кошелька: {bad:?}"));
    }
    if n == 0 {
        return Err(format!("балансы баз ни одного кошелька «DEX ↔ DEX» не прочитаны: {}", why.join("; ")));
    }
    Ok(Some(held))
}

/// Что делает: прочитать, если в памяти нет итога этого блока (раз на блок). Принимает: котировку, память. Ошибок нет.
pub async fn refresh(q: &Quoting, m: &mut Memory) {
    let block = q.heads.latest().map_or(0, |h| h.number);
    if m.held.as_ref().is_some_and(|(b, _)| *b == block) {
        return;
    }
    let mut bases = q.ctx.settings.addresses("dex_dex.base_tokens", q.ctx.at()).unwrap_or_default();
    // Решение 579, этап 3 (A1): и токены кассы (place_cash.rs) — база режима кошелька не только из base_tokens.
    let cash = super::super::place_cash::of(q.ctx.place.id).held();
    bases.extend(cash.into_keys().filter(|t| !bases.contains(t)).collect::<Vec<_>>());
    m.held = Some((block, read(q, &bases).await));
}

/// Что делает: причина «не готова» по последнему чтению: не прочитан ни один кошелёк. Ошибок нет.
pub fn why(m: &Memory) -> Option<String> {
    m.held.as_ref().and_then(|(_, h)| h.as_ref().err().cloned())
}
