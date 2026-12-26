//! Файл: venues/bsc_dex/pools/algebra_probe.rs
//! Что делает: решение 687, дополнение — «ожидалось без налога» пробы у Supernova, Cypher и Theorem: вызов официального квотера от
//! кошелька пробы внутри симуляции. Квотеру нужен customDeployer пула (кто создал пул в фабрике Algebra); его находит
//! supernova.rs role при каждом чтении пула, здесь он запоминается по (площадка DEX, пул) — у пула он неизменяем (часть
//! CREATE2). До решения quote/quoter_calls.rs отвечал отказом, и у этих пулов никогда не измерялись газ и налоги.
//! Сверка с квотером и расчёт не меняются: у них свои вызовы (supernova.rs quote, cypher_quotes.rs).
//! Кто вызывает: supernova.rs role (remember), quote/v2_pair_probe.rs (request, payout).
//! От чего зависит: ctx.rs, gateway/shard_map.rs, nami.rs и theorem.rs (calldata и ответ квотеров).
//! Настройки: dex.quoter [DEX].

use std::sync::LazyLock;

use alloy_primitives::{Address, Bytes, U256};

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::shard_map::ShardMap;

use super::super::ctx::Ctx;
use super::family_variant::Variant;
use super::registry::Entry;
use super::{nami, theorem};

/// customDeployer пула по (площадка DEX, пул); 0 — пул создан самой фабрикой.
static DEPLOYERS: LazyLock<ShardMap<(&'static str, Address), Address>> =
    LazyLock::new(ShardMap::default);

/// Запомнить customDeployer пула (сверен с CREATE2 фабрики). Ошибок нет.
pub(super) fn remember(venue: &'static str, pool: Address, deployer: Address) {
    DEPLOYERS.insert((venue, pool), deployer);
}

/// Вид, чей квотер спрашивается здесь. Ошибок нет.
fn on(v: Variant) -> bool {
    v == Variant::SupernovaIntegral || v.caller_algebra()
}

/// Вызов квотера для пробы. Принимает: окружение, пул, токен входа, сумму. Возвращает: None — вид не этот; (адрес, данные).
/// Ошибки: InvalidAddress — вход не из пары; NotApplicable — пул ещё не читался; NotConfigured — dex.quoter.
pub(in crate::venues::bsc_dex) fn request(
    ctx: &Ctx,
    e: &Entry,
    input: Address,
    amount: U256,
) -> Option<GatewayResult<(Address, Bytes)>> {
    on(e.family.variant).then(|| {
        let output = match input {
            a if a == e.pool.token0 => e.pool.token1,
            a if a == e.pool.token1 => e.pool.token0,
            _ => return Err(ctx.err(ErrorCode::InvalidAddress, "Вход не входит в пару Algebra")),
        };
        let pool = e.pool.reference.address();
        let deployer = DEPLOYERS.get(&(ctx.place.id, pool)).ok_or_else(|| {
            let why = format!(
                "{}: пул ещё не прочитан, его customDeployer не известен",
                e.family.title
            );
            ctx.err(ErrorCode::NotApplicable, why)
        })?;
        let data = if e.family.variant == Variant::TheoremIntegral {
            theorem::calldata(input, output, amount, deployer)
        } else {
            nami::custom_calldata(input, output, amount, deployer)
        };
        Ok((ctx.dex_addr("dex.quoter", e.family.id)?, data))
    })
}

/// Разбор ответа request. Возвращает: None — вид не этот; Some(None) — ответ не по ABI или вход взят не весь. Ошибок нет.
pub(in crate::venues::bsc_dex) fn payout(
    e: &Entry,
    raw: &[u8],
    amount: U256,
) -> Option<Option<U256>> {
    on(e.family.variant).then(|| {
        if e.family.variant == Variant::TheoremIntegral {
            theorem::output(raw, amount)
        } else {
            nami::decoded(raw)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::venues::bsc_dex::pools::family_variant;

    /// Только три вида; у Nami — прежний путь (quote/quoter_calls.rs).
    #[test]
    fn three_kinds() {
        for (kind, mine) in [
            ("algebra_integral_supernova", true),
            ("algebra_integral_cypher", true),
            ("algebra_integral_theorem", true),
            ("algebra_integral_nami", false),
            ("uniswap_v3", false),
        ] {
            assert_eq!(on(family_variant::of(kind)), mine, "{kind}");
        }
    }
}
