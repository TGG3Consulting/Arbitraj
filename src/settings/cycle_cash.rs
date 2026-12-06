//! Закреплённая область расчёта замкнутого DEX-цикла. Отдельна от валюты котировок DEX и переводов CEX.
//! Аудит f9c83908, п. 10: режимы «мост» / «свой токен» и необязательные знаки (decimals) в профиле; проверка —
//! venues/bsc_dex/pools/cycle_cash.rs verify.
use super::{scope::Scope, store::Store};
use alloy_primitives::{Address, B256, keccak256};

pub const KEY: &str = "dex_dex.bridged_usdt";

/// Профиль расчётного USDT. Аудит f9c83908, п. 10: два режима — «мост» (remote и bridge заданы: ERC20 моста L2,
/// связка l1Token / l2Bridge сверяется) и «свой токен» (remote и bridge — нулевые: связка моста не сверяется);
/// `decimals` — знаки из профиля (None — не заданы: не сверяются, код токена закреплён `runtime`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Profile {
    pub chain: u64,
    pub token: Address,
    pub remote: Address,
    pub bridge: Address,
    pub runtime: B256,
    pub decimals: Option<u8>,
}

impl Profile {
    /// Режим «мост»: заданы исходный токен L1 и мост. Ошибок нет.
    pub fn bridged(&self) -> bool {
        !self.remote.is_zero() && !self.bridge.is_zero()
    }
}

/// Что делает: профиль площадки из хранилища. Принимает: хранилище, площадку. Возвращает: профиль; None — не задан
/// или пуст. Ошибки (текст): формат (parse) или chainId профиля ≠ dex.evm_chain_id площадки.
pub fn read(s: &Store, venue: &str) -> Result<Option<Profile>, String> {
    let scope = Scope::Venue(venue.to_owned());
    let Some(value) = s.get_exact(KEY, &scope) else {
        return Ok(None);
    };
    let chain = s
        .get_exact("dex.evm_chain_id", &scope)
        .and_then(|v| v.as_u64());
    parse(value.as_str(), venue, chain)
}

/// Что делает: разбор строки профиля (без хранилища). Принимает: текст (None — значение не строка), площадку (для
/// текста ошибки), dex.evm_chain_id площадки. Формат: 3–4 слова — свой токен (chainId, адрес, keccak256 runtime[,
/// знаки]); 5–6 слов — мост (chainId, адрес, исходный L1 токен, мост, keccak256 runtime[, знаки]). Возвращает:
/// профиль; None — пустая строка. Ошибки (текст): формат, нули, chainId ≠ сети площадки.
pub fn parse(
    value: Option<&str>,
    venue: &str,
    venue_chain: Option<u64>,
) -> Result<Option<Profile>, String> {
    let fail = || {
        format!(
            "{KEY} [{venue}]: нужны chainId, адрес USDT, [исходный L1 USDT и мост — режим моста], keccak256 runtime этой \
             сети и, по желанию, знаки (decimals)"
        )
    };
    let raw = value.ok_or_else(fail)?.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let words: Vec<&str> = raw.split_whitespace().collect();
    // 3–4 слова — свой токен (chainId, USDT, runtime[, знаки]); 5–6 — мост (+ исходный L1 USDT и мост).
    let bridged = match words.len() {
        3 | 4 => false,
        5 | 6 => true,
        _ => return Err(fail()),
    };
    let addr = |w: &str| w.parse::<Address>().map_err(|_| fail());
    let (link, rest) = if bridged {
        ((addr(words[2])?, addr(words[3])?), &words[4..])
    } else {
        ((Address::ZERO, Address::ZERO), &words[2..])
    };
    let p = Profile {
        chain: words[0].parse().map_err(|_| fail())?,
        token: addr(words[1])?,
        remote: link.0,
        bridge: link.1,
        runtime: rest[0].parse().map_err(|_| fail())?,
        decimals: rest
            .get(1)
            .map(|w| w.parse().map_err(|_| fail()))
            .transpose()?,
    };
    if p.chain == 0
        || p.token.is_zero()
        || (bridged && (p.remote.is_zero() || p.bridge.is_zero()))
        || (bridged && (p.bridge == p.token || p.remote == p.token))
        || p.runtime.is_zero()
        || p.runtime == keccak256([])
        || venue_chain != Some(p.chain)
    {
        return Err(fail());
    }
    Ok(Some(p))
}
