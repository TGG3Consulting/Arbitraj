//! Файл: venues/bsc_dex/pools/v4_native.rs
//! Что делает: нативная монета сети (ETH в Base/Ethereum, BNB в BSC) в пулах обычного Uniswap V4 (dex.kind uniswap_v4,
//! без вариантов launch_* / deli_*) — по образцу ekubo_native.rs и flux_native.rs. В PoolKey нативная валюта —
//! currency0 = адрес 0 (v4-core src/types/Currency.sol: `Currency ADDRESS_ZERO`, `isAddressZero`; PoolKey.sol —
//! currency0 < currency1, поэтому нативная всегда currency0). Бот работает только с токенами: в паре пула и в графе
//! вместо адреса 0 — обёртка dex.native_wrapped (WETH / WBNB), порядок пары — порядок КЛЮЧА (token0 = обёртка на месте
//! currency0, как flux_native.rs economic и launch_market.rs currencies), поэтому направление обмена (zeroForOne =
//! вход token0) и математика пула не меняются. Признак «нативный» — сам ключ (Entry.key: currency0 = адрес 0) — он
//! хранится в реестре без изменений; PoolId считается по ключу как есть.
//! Котировка: квотер V4 (quote/quoter_calls.rs) получает ключ как есть (currency0 = 0) и zeroForOne по token0 — то же,
//! что считает своя математика пула (V4Quoter.quoteExactInputSingle, v4-periphery src/lens/V4Quoter.sol).
//! Исполнение: шага UNI_V4 исполнителя с нативной валютой нет (exec/executor/entry.rs fits — «native»), а команда
//! V4_SWAP Universal Router у бота платит/получает токен пары (SETTLE_ALL / TAKE_ALL по token0 = обёртке) без шагов
//! UNWRAP_WETH / WRAP_ETH и SETTLE нативной валюты (v4-periphery V4Router.sol, DeltaResolver._settle: нативная — оплата
//! value) — поэтому такой пул в сделку не идёт: причина — refusal (exec/solidly_gate.rs reason, swap_v4.rs).
//! Кто вызывает: pools/discover_v4.rs (parse_opt), pools/verify_v4.rs (decide), exec/solidly_gate.rs (reason),
//! exec/swap_v4.rs (command).
//! От чего зависит: discover.rs (Found), families.rs, key.rs, registry.rs (Entry).
//! Настройки: dex.native_wrapped [площадка] (передаёт вызывающий).

use alloy_primitives::Address;

use super::discover::Found;
use super::families::{Family, Proto};
use super::key::PoolKey;
use super::registry::Entry;

/// Что делает: относится ли правило к виду пула — обычный Uniswap V4 (не launch_* и не deli_*: у них своё правило
/// валют — launch_market.rs, deli_keys.rs). Принимает: вид. Возвращает: да/нет. Ошибок нет.
pub fn applies(f: &Family) -> bool {
    f.proto == Proto::UniswapV4 && !f.variant.launch() && !f.variant.deli()
}

/// Что делает: найденный пул с нативной currency0 → пара с обёрткой на месте currency0 (ключ не меняется).
/// Принимает: найденный пул (from_key: token0/token1 — валюты ключа), обёртку (dex.native_wrapped; None — не задана).
/// Возвращает: Ok — пул (без нативной — как был); Err — причина, почему пул не берётся: обёртка не задана или ключ —
/// нативная и сама обёртка (в графе это один токен). Ошибок иных нет.
pub fn substitute(mut found: Found, wrapped: Option<Address>) -> Result<Found, String> {
    if !found.token0.is_zero() {
        return Ok(found);
    }
    let Some(w) = wrapped.filter(|w| !w.is_zero()) else {
        return Err(format!(
            "{}: currency0 пула — нативная монета (адрес 0), а dex.native_wrapped не задана — пул не берётся",
            found.family.title
        ));
    };
    if found.token1 == w {
        return Err(format!(
            "{}: пул нативная монета / её обёртка {w:#x} — в графе это один токен, пул не берётся",
            found.family.title
        ));
    }
    found.token0 = w;
    if found.coin.is_zero() {
        found.coin = w;
    }
    Ok(found)
}

/// Что делает: пул реестра — обычный Uniswap V4 с нативной currency0 в ключе. Принимает: запись реестра. Ошибок нет.
pub fn is_native(e: &Entry) -> bool {
    applies(e.family) && matches!(&e.key, Some(PoolKey::Uniswap(k)) if k.currency0.is_zero())
}

/// Что делает: причина, почему пул с нативной валютой не исполняется (для карточки сигнала и отказа сборки).
/// Принимает: запись реестра. Возвращает: Some(причина) — пул нативный; None — обычный пул. Ошибок нет.
pub fn refusal(e: &Entry) -> Option<String> {
    is_native(e).then(|| {
        format!(
            "{} {:?}: пул Uniswap V4 с нативной монетой (currency0 = адрес 0) — исполнение не поддержано (шаг \
             исполнителя UNI_V4 нативную валюту не принимает, команда V4_SWAP бота без WRAP_ETH / UNWRAP_WETH) — сигнал",
            e.family.id, e.pool.reference
        )
    })
}
