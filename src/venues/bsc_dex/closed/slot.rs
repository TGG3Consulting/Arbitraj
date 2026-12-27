//! Файл: venues/bsc_dex/closed/slot.rs
//! Что делает: решение 735 — на сколько блоков дальше целиться, если слот следующего блока уже начался. Блок Ethereum выходит
//! раз в 12 с по часам, а узел отдаёт его через 1–4 с. Всё это время «голова + 1» — блок, который строители уже собрали:
//! обмен, посланный только на него, не войдёт. Прежняя цель остаётся (слот мог быть пропущен, а поздняя заявка иногда успевает),
//! к ней добавляются следующие блоки: откат в блок не попадает, поэтому лишний целевой блок денег не стоит.
//! Кто вызывает: closed/send.rs send. От чего зависит: ничего. Настроек, запросов и ожиданий нет.
//!
//! Слот 12 с — SECONDS_PER_SLOT, https://github.com/ethereum/consensus-specs (phase0/beacon-chain.md, Time parameters).

/// Сеть с расписанием слотов.
const CHAIN: u64 = 1;
/// Длина слота, мс.
const SLOT_MS: u64 = 12_000;
/// Больше не добавляем: дальше — уже остановка головы, а не опоздание.
const MOST: u64 = 2;

/// Сколько слотов началось после блока головы. Принимает: сеть, голову, (номер, время) последнего блока с известным временем,
/// часы, мс. Возвращает: 0 — слот следующего блока ещё не начался, другая сеть или время блока головы неизвестно.
pub fn passed(chain_id: u64, head: u64, known: Option<(u64, u64)>, now_ms: u64) -> u64 {
    let Some((_, secs)) = known.filter(|(n, _)| chain_id == CHAIN && *n == head) else {
        return 0;
    };
    (now_ms.saturating_sub(secs.saturating_mul(1000)) / SLOT_MS).min(MOST)
}

#[cfg(test)]
mod tests {
    use super::passed;

    // Живой случай 26.12.2026 10:08:23,765, бот Ethereum, WOO: голова 26713831 (10:08:11), цель была только 26713832 — его слот
    // начался в 10:08:23. Цена пула не менялась ещё четыре блока, покупка не вошла.
    const HEAD: u64 = 26_713_831;
    const AT: u64 = 1_798_279_691;

    #[test]
    fn late_bundle_gets_the_next_block() {
        assert_eq!(passed(1, HEAD, Some((HEAD, AT)), 1_798_279_703_765), 1);
    }

    #[test]
    fn bundle_in_time_keeps_its_target() {
        assert_eq!(passed(1, HEAD, Some((HEAD, AT)), 1_798_279_702_999), 0);
        // Часы сервера отстали от времени блока.
        assert_eq!(passed(1, HEAD, Some((HEAD, AT)), 1_798_279_690_000), 0);
    }

    #[test]
    fn missed_slots_are_limited() {
        assert_eq!(passed(1, HEAD, Some((HEAD, AT)), 1_798_279_715_000), 2);
        assert_eq!(passed(1, HEAD, Some((HEAD, AT)), 1_798_279_900_000), 2);
    }

    #[test]
    fn unknown_time_and_other_networks_are_unchanged() {
        assert_eq!(passed(1, HEAD, None, 1_798_279_703_765), 0);
        assert_eq!(passed(1, HEAD, Some((HEAD - 1, AT)), 1_798_279_703_765), 0);
        assert_eq!(passed(8453, HEAD, Some((HEAD, AT)), 1_798_279_703_765), 0);
    }
}
