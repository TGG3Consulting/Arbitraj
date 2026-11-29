//! Файл: venues/bsc_dex/pools/v4_native.rs
//! Что делает: пул Uniswap V4 / PancakeSwap Infinity с нативной монетой сети (валюта address(0) в PoolKey: ETH на
//! Base и Ethereum, BNB на BSC). Такой пул бот сейчас не исполняет ни одним путём — здесь признак и единая причина
//! отказа для справочника (directory/view.rs) и проверки ключа (pools/verify_v4.rs). Без сети.
//! Кто вызывает: pools/verify_v4.rs (decide), directory/view.rs (статус «не поддержан»).
//! От чего зависит: key.rs (PoolKey).
//! Настройки: нет (тикер для текста — dex.native_ticker, его передаёт вызывающий).
//!
//! Почему не исполняется (факт кода, 29.11.2026):
//! - контракт-исполнитель: contracts/ArbExecutor.sol `_dir` — `require(c0 != address(0), "native")` для шагов
//!   UNI_V4 / INF_CL / INF_BIN; sync/settle/take в `_singletonCb` — только ERC-20 (перевод `_transfer`);
//! - Universal Router (exec/swap_v4.rs): SETTLE_ALL / TAKE_ALL получают адрес токена ордера (обёртку), а не
//!   address(0); exec/native.rs `pool_ok` / `adapt` пускают нативную монету (value + WRAP_ETH / UNWRAP_WETH) только
//!   через V2 / V3 (решение 62).
//!
//! Что нужно для поддержки — docs/TASKS.md, T-NET-NATIVE-POOL.
//!
//! Нативная валюта в V4 — address(0): v4-core src/types/Currency.sol (`CurrencyLibrary.ADDRESS_ZERO`, isAddressZero),
//! settle с value — PoolManager.sol `settle() payable` (`_settle`: для address(0) оплачено = msg.value);
//! Infinity — infinity-core src/types/Currency.sol, Vault.sol `settle() payable`.

use alloy_primitives::Address;

use super::key::PoolKey;

/// Есть ли в ключе нативная валюта. Валюты ключа отсортированы (currency0 < currency1), поэтому address(0) может быть
/// только currency0. Принимает: ключ. Возвращает: true — пул с нативной монетой. Ошибок нет.
pub fn is_native(key: &PoolKey) -> bool {
    let c0: Address = match key {
        PoolKey::Infinity(k) => k.currency0,
        PoolKey::Uniswap(k) => k.currency0,
    };
    c0.is_zero()
}

/// Название нативной монеты для текста. Принимает: тикер (None или пусто — общее название). Ошибок нет.
fn unit(ticker: Option<&str>) -> String {
    match ticker.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => format!("нативной {t}"),
        None => "нативной монетой сети".into(),
    }
}

/// Причина отказа проверки ключа V4 / Infinity с нативной валютой (pools/verify_v4.rs). Принимает: тикер нативной
/// монеты (dex.native_ticker; None или пусто — общее название). Возвращает: текст. Ошибок нет.
pub fn reason(ticker: Option<&str>) -> String {
    format!(
        "пул V4 / Infinity с {} (валюта 0x0): исполнение не поддержано (шаг V4 native) — исполнитель и Universal \
         Router платят и получают только ERC-20 (docs/TASKS.md, T-NET-NATIVE-POOL)",
        unit(ticker)
    )
}

/// Статус строки справочника индексатора, у которой встречная валюта — 0x0 (directory/view.rs): такая строка в
/// проверку не идёт (directory::is_relevant), у V4 / Infinity с нативной валютой исполнения нет. Принимает: тикер.
/// Возвращает: текст. Ошибок нет.
pub fn directory_reason(ticker: Option<&str>) -> String {
    format!(
        "пул с {} (валюта 0x0): строка не проверяется; пулы V4 / Infinity с нативной валютой не исполняются \
         (шаг V4 native, docs/TASKS.md, T-NET-NATIVE-POOL)",
        unit(ticker)
    )
}
