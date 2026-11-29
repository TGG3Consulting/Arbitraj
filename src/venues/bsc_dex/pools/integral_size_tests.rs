//! Файл: venues/bsc_dex/pools/integral_size_tests.rs
//! Что делает: тест аудита (сдвиг поколения настроек): чтение Integral SIZE, во время которого настройки сменились,
//! даёт Verdict::Failed (повтор dex.verify_retry_s), а не Rejected с ложной причиной; настоящий отказ (bad,
//! NotApplicable) — по-прежнему Rejected. Хранилище настроек — настоящая SQLite (settings_epoch_tests.rs ctx), без моков.
//! Кто вызывает: cargo test (integral_size.rs, mod tests).
//! От чего зависит: integral_size.rs (judge, bad), settings_epoch.rs (check), families.rs, verify.rs (Candidate).

use alloy_primitives::Address;

use super::super::families;
use super::super::verify::{Candidate, Verdict};
use super::{bad, judge};
use crate::venues::bsc_dex::settings_epoch::{self, MOVED, tests};

/// Что делает: кандидат для итога проверки (вид DEX и адреса на итог при ошибке не влияют).
/// Возвращает: кандидата. Паника — вида нет в каталоге семейств (это тест).
fn candidate() -> Candidate {
    Candidate {
        family: families::make("pancakeswap_v2", "pancakeswap_v2").unwrap(),
        pool: format!("{:#x}", Address::repeat_byte(1)),
        coin: Address::repeat_byte(2),
        quote: Address::repeat_byte(3),
    }
}

#[tokio::test]
async fn generation_shift_is_failed_not_rejected() {
    let c = tests::ctx("integral").await;
    // Как в state/module: поколение до чтения, чтение, сверка после — между ними правка настройки.
    let g = c.settings.generation();
    tests::shift(&c, 7).await;
    let moved = settings_epoch::check(&c, g).unwrap_err();
    match judge(&candidate(), Err(moved)) {
        Verdict::Failed(why) => assert_eq!(why, MOVED),
        _ => panic!("сдвиг поколения настроек должен давать Failed (повтор), а не отказ"),
    }
    // Настоящий отказ (роли/реестр не совпали) — по-прежнему Rejected.
    assert!(matches!(
        judge(&candidate(), Err(bad(&c))),
        Verdict::Rejected(_)
    ));
}
