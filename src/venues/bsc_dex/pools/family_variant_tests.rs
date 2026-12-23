//! Файл: venues/bsc_dex/pools/family_variant_tests.rs — тесты вариантов вида DEX (вынесено из family_variant.rs, Н9).
use super::{Variant, of};

/// Прежние значения dex.kind остаются Base (поведение BSC не меняется), v1 — свой вариант.
#[test]
fn variant_by_kind() {
    assert_eq!(of("kyber_elastic"), Variant::Base);
    assert_eq!(of("saddle_stableswap"), Variant::Base);
    assert_eq!(of("kyber_elastic_v1"), Variant::ElasticV1);
    assert_eq!(of("slipstream"), Variant::Base);
    assert_eq!(of("slipstream_aero"), Variant::SlipstreamAero);
    assert_eq!(of("curve_stableswap"), Variant::Base);
    assert_eq!(of("curve_stableswap_plain"), Variant::CurvePlain);
    assert_eq!(of("curve_stableswap_meta"), Variant::CurveMeta);
    assert_eq!(of("curve_stableswap_oracle"), Variant::CurveOracle);
    assert_eq!(of("curve_crypto2_v1"), Variant::CryptoPair);
    assert_eq!(of("curve_tricrypto_v1"), Variant::Base);
    assert_eq!(of("v3_fork"), Variant::Base);
    assert_eq!(of("v3_fork_ramses"), Variant::RamsesCl);
    assert_eq!(of("slipstream_ramses"), Variant::RamsesClV2);
    assert_eq!(of("solidly_v1"), Variant::Base);
    assert_eq!(of("solidly_v1_ramses"), Variant::RamsesLegacy);
}
