//! Проверка решения 624 на живой квитанции пакетной выплаты (tests/data/batched_deposit_2026_11_24): deposit_log.rs и суммы
//! core/cash_transfer/proof.rs.
use rust_decimal::Decimal;

use super::{cases, pick};
use crate::venues::bsc_dex::num;

/// Решение 624: в пакетной выплате MEXC и других бирж на свой кошелёк — несколько приходов; возврату достаётся приход его суммы
/// (вывод без комиссии или целиком), чужой не берётся. Приходы — живая квитанция TLOS, комиссия — параметр теста.
#[test]
fn packet_payout_gives_each_return_its_own_credit() {
    use crate::core::cash_transfer::{clue::Clue, proof::sums};
    use crate::core::types::{Asset, Cost, CostKind, Transfer, TransferStatus, VenueId};
    let [(r, h, token, w), _] = cases();
    let clue = |amount: &str, fee: &str| Clue {
        sent: Some(Box::new(Transfer {
            venue: VenueId("mexc".into()),
            asset: Asset { chain: None, ticker: "USDT".into(), contract: None },
            network: "BSC".into(),
            amount: amount.parse().unwrap(),
            status: TransferStatus::Sent,
            venue_ref: "id".into(),
            tx_hash: None,
            fee: Some(Cost::new(CostKind::WithdrawFee, fee.parse().unwrap(), "USDT", false)),
            updated_at: chrono::Utc::now(),
        })),
        ..Clue::default()
    };
    let found = |c: &Clue| {
        let units = |v: Decimal| num::to_units(v, 18);
        sums(c).into_iter().find_map(|v| pick(&r, token, w, h, units(v)).ok()).map(|(i, _)| i)
    };
    assert!(pick(&r, token, w, h, None).is_err());
    assert_eq!(found(&clue("62.35492211", "1")), Some(143));
    assert_eq!(found(&clue("122.59313556", "1")), Some(144));
    assert_eq!(found(&clue("80", "1")), None);
}
