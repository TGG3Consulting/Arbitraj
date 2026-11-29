//! Файл: venues/bsc_dex/profile_chain.rs
//! Что делает: аудит settle-node п. 5 — номера сетей источников одной сети (Ryze и Hanji — Base; Fermi и Tokenlon —
//! Ethereum) не зашиты числами в адаптере: chainId берётся из профиля сети (settings/evm_profiles.rs PROFILES — один
//! источник идентичности площадок Base и Ethereum) при сборке, а площадка сверяется по своему dex.evm_chain_id
//! (Ctx::chain_id). Поведение прежнее: те же 8453 и 1, что были в коде.
//! Кто вызывает: resubscribe.rs (книги и ленты сети), ryze.rs (CHAIN_ID домена EIP-712), fermi.rs (сеть источника).
//! От чего зависит: settings/evm_profiles.rs (PROFILES), ctx_chain.rs (chain_id).
//! Настройки: dex.evm_chain_id [площадка DEX] (читается, новых настроек нет).

use crate::settings::evm_profiles::PROFILES;

use super::ctx::Ctx;

/// chainId сети Base по профилю (chain «base»).
pub const BASE: u64 = chain_id_of("base");
/// chainId сети Ethereum по профилю (chain «ethereum»).
pub const ETHEREUM: u64 = chain_id_of("ethereum");

/// Что делает: chainId профиля сети по id сети в боте (dex.chain профиля). Вызывается только при сборке (const):
/// профиля нет — ошибка сборки, а не работы. Принимает: id сети. Возвращает: chainId.
const fn chain_id_of(chain: &str) -> u64 {
    let mut i = 0;
    while i < PROFILES.len() {
        if same(PROFILES[i].chain, chain) {
            return PROFILES[i].evm_chain_id;
        }
        i += 1;
    }
    panic!("нет профиля сети в settings/evm_profiles.rs")
}

/// Что делает: побайтное равенство строк при сборке. Принимает: две строки. Возвращает: равны ли. Ошибок нет.
const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Что делает: площадка в сети с этим chainId (dex.evm_chain_id площадки равен ему). Принимает: окружение, chainId
/// профиля (BASE, ETHEREUM). Возвращает: да/нет (dex.evm_chain_id не задана — нет). Ошибок нет.
pub fn on(ctx: &Ctx, chain_id: u64) -> bool {
    ctx.chain_id() == Some(chain_id)
}
