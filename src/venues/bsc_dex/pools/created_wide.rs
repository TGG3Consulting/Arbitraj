//! Файл: venues/bsc_dex/pools/created_wide.rs
//! Что делает: форма подписки на событие создания пула по тому, где в событии лежат токены. Обычные события
//! (PairCreated V2, PoolCreated V3, Initialize V4) несут токены в topics[1..2] (V4 — [2..3]) — подписка с встречным
//! токеном в индексированном поле. У части семейств токены не индексированы — фильтр по встречному токену в topics
//! не совпадёт никогда: таким нужна подписка {address, topics:[t0]} и пропуск по topic0 (как у Aqua и Bancor), а
//! монету отбирает created_log.rs (take: монета подписки). У Carbon и Metric токены — topics[2] и topics[3]: нужен
//! вариант с встречным токеном в topics[3].
//! Кто вызывает: created.rs (filters, relevant_for_quote).
//! От чего зависит: families.rs, abi_dodo.rs, abi_maverick.rs, maverick_one.rs, created_crypto.rs, abi_crypto_v1.rs, abi_basin.rs,
//! stabull.rs, carbon.rs, abi_metric.rs.
//!
//! Подписи событий (индексированность полей) — ABI в файлах выше:
//! - IMaverickV2Factory::PoolCreated — ни одного indexed (abi_maverick.rs);
//! - IMaverickOne::PoolCreated — ни одного indexed (maverick_one.rs);
//! - TwocryptoPoolDeployed / TricryptoPoolDeployed — ни одного indexed (created_crypto.rs);
//! - CryptoPoolDeployed — ни одного indexed (abi_crypto_v1.rs);
//! - BoreWell — ни одного indexed (abi_basin.rs);
//! - IStabull::NewCurve(caller indexed, id indexed, curve indexed) — токенов в событии нет (stabull.rs);
//! - IDodoFactory::NewDVM / NewDPP / NewDSP — ни одного indexed (abi_dodo.rs). Решение арбитра 29.11.2026: событие
//!   терялось и на BSC — исправление базового поведения, меняется для всех сетей;
//! - ICarbon::PairCreated(pairId indexed, token0 indexed, token1 indexed) (carbon.rs);
//! - IMetricOmmFactory::PoolCreated(poolAddress indexed, token0 indexed, token1 indexed) (abi_metric.rs).

use alloy::sol_types::SolEvent;
use alloy_primitives::B256;

use super::families::{Family, Proto};
use super::family_variant::Variant;

/// Где в событии создания лежат токены пула.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Токены — topics[1] и topics[2] (V2/V3) или topics[2] и topics[3] (V4): обычные два варианта фильтра.
    Indexed,
    /// Токенов в topics нет: подписка {address, topics:[t0]}, пропуск по topic0.
    Wide,
    /// Токены — topics[2] и topics[3] у события не V4 (Carbon, Metric): варианты [t0, null, usdt] и
    /// [t0, null, null, usdt].
    Shifted,
}

/// Форма события создания вида DEX. Принимает: вид. Возвращает: форму. Ошибок нет.
pub fn shape(f: &Family) -> Shape {
    if f.proto == Proto::Maverick
        || f.proto == Proto::BasinWell
        || f.proto.is_curve_crypto()
        || f.proto.is_dodo()
        || matches!(f.variant, Variant::MaverickOne | Variant::Stabull)
    {
        return Shape::Wide;
    }
    if f.proto == Proto::MetricOmm || f.variant == Variant::Carbon {
        return Shape::Shifted;
    }
    Shape::Indexed
}

/// topic0 событий создания без токенов в topics (Shape::Wide): такие логи пропускаются в created_log.rs без
/// проверки монеты в topics. Принимает: ничего. Возвращает: подписи событий. Ошибок нет.
pub fn topics() -> [B256; 10] {
    [
        super::abi_maverick::IMaverickV2Factory::PoolCreated::SIGNATURE_HASH,
        super::maverick_one::IMaverickOne::PoolCreated::SIGNATURE_HASH,
        super::created_crypto::INgFactory::TwocryptoPoolDeployed::SIGNATURE_HASH,
        super::created_crypto::INgFactory::TricryptoPoolDeployed::SIGNATURE_HASH,
        super::abi_crypto_v1::ICryptoFactoryV1::CryptoPoolDeployed::SIGNATURE_HASH,
        super::abi_basin::IBasinAquifer::BoreWell::SIGNATURE_HASH,
        super::stabull::IStabull::NewCurve::SIGNATURE_HASH,
        super::abi_dodo::IDodoFactory::NewDVM::SIGNATURE_HASH,
        super::abi_dodo::IDodoFactory::NewDPP::SIGNATURE_HASH,
        super::abi_dodo::IDodoFactory::NewDSP::SIGNATURE_HASH,
    ]
}

#[cfg(test)]
#[path = "created_wide_tests.rs"]
mod tests;
