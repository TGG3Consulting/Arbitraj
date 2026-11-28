//! Файл: venues/bsc_dex/num.rs
//! Что делает: перевод сумм блокчейна (целое U256 в минимальных единицах токена) в Decimal и обратно
//! с учётом decimals токена — без float и без потери точности.
//! Кто вызывает: wallet/balances.rs, quote/*, exec/*, check/*.
//! От чего зависит: alloy-primitives, rust_decimal.
//! Настройки: нет.
//!
//! decimals токена берётся из самого контракта (ERC-20 decimals(), https://eips.ethereum.org/EIPS/eip-20);
//! у BNB 18 знаков: 1 BNB = 10^18 wei — единица газа и баланса узла (eth_getBalance возвращает wei,
//! https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/state.yaml).

use alloy_primitives::U256;
use rust_decimal::Decimal;

/// Знаков после запятой у BNB (wei) — единица протокола, см. шапку файла.
pub const BNB_DECIMALS: u8 = 18;

/// Знаков после запятой у нативной монеты любой EVM-сети площадки (ETH в Ethereum и Base, BNB в BSC): wei = 10⁻¹⁸
/// монеты — Ethereum Yellow Paper, приложение «Ether» (то же число, что BNB_DECIMALS; имя — без сети).
pub const NATIVE_DECIMALS: u8 = BNB_DECIMALS;

/// Целое в минимальных единицах → Decimal.
/// Мантисса Decimal — 96 бит (до ~7,9·10^28). Не помещается с полными decimals (огромный выпуск токена) — младшие
/// знаки дробной части отбрасываются вниз, пока число не поместится: точность — 28 значащих цифр, переполнения нет.
/// Принимает: сумму, decimals. Возвращает: Decimal; None — decimals больше 28 или целая часть больше ~7,9·10^28.
pub fn to_decimal(v: U256, decimals: u8) -> Option<Decimal> {
    let mut scale = u32::from(decimals);
    if scale > Decimal::MAX_SCALE {
        return None;
    }
    let max = U256::from(u128::MAX >> 32);
    let ten = U256::from(10u8);
    let mut v = v;
    while v > max {
        if scale == 0 {
            return None;
        }
        v /= ten;
        scale -= 1;
    }
    Decimal::try_from_i128_with_scale(i128::try_from(v).ok()?, scale).ok()
}

/// Decimal → целое в минимальных единицах, остаток меньше единицы отбрасывается (округление вниз).
/// Принимает: неотрицательную сумму, decimals. Возвращает: U256; None — сумма отрицательная
/// или переполнение при умножении на 10^decimals.
pub fn to_units(v: Decimal, decimals: u8) -> Option<U256> {
    if v.is_sign_negative() {
        return None;
    }
    let scale = v.scale();
    let mantissa = U256::from(u128::try_from(v.mantissa()).ok()?);
    let d = u32::from(decimals);
    // Решение 410 (t195): 10^k — из таблицы, посчитанной при сборке (math/ten.rs checked: то же, что checked_pow).
    if d >= scale {
        mantissa.checked_mul(super::math::ten::checked(d - scale)?)
    } else {
        Some(mantissa / super::math::ten::checked(scale - d)?)
    }
}

/// Точная сумма по одному из двух представлений, без округления долей минимальной единицы токена.
pub(super) fn exact_amount(raw: Option<&str>, tokens: Option<&str>, precision: u8) -> Option<U256> {
    let digits = match (raw, tokens) {
        (Some(v), None) => v.to_owned(),
        (None, Some(v)) => {
            let (whole, fraction) = v.split_once('.').unwrap_or((v, ""));
            if whole.is_empty()
                || !whole.bytes().all(|b| b.is_ascii_digit())
                || !fraction.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let fraction = fraction.trim_end_matches('0');
            let pad = usize::from(precision).checked_sub(fraction.len())?;
            format!("{whole}{fraction}{}", "0".repeat(pad))
        }
        _ => return None,
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    U256::from_str_radix(&digits, 10)
        .ok()
        .filter(|v| !v.is_zero())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    /// Перевод туда и обратно без потерь; лишние знаки отбрасываются вниз.
    #[test]
    fn round_trip() {
        let wei = U256::from(1_234_500_000_000_000_000u128);
        let d = to_decimal(wei, BNB_DECIMALS).unwrap();
        assert_eq!(d, Decimal::from_str("1.2345").unwrap());
        assert_eq!(to_units(d, BNB_DECIMALS).unwrap(), wei);
        assert_eq!(
            to_units(Decimal::from_str("1.239").unwrap(), 2).unwrap(),
            U256::from(123u8)
        );
        assert!(to_units(Decimal::from_str("-1").unwrap(), 2).is_none());
        assert!(to_decimal(U256::MAX, 18).is_none());
    }

    /// Огромный выпуск: 10^12 монет с 18 знаками (10^30 единиц) не помещается с полными знаками — младшие знаки
    /// отбрасываются вниз, целая часть точна.
    #[test]
    fn huge_supply_truncates_low_digits() {
        let ten = U256::from(10u8);
        let v = ten.pow(U256::from(30u8)) + U256::from(123u8);
        // 10^30 + 123 → два младших знака отброшены: 10^28 + 1 с 16 знаками.
        assert_eq!(
            to_decimal(v, 18).unwrap(),
            Decimal::from_str("1000000000000.0000000000000001").unwrap()
        );
        let max96 = U256::from(u128::MAX >> 32);
        assert_eq!(to_decimal(max96, 0).unwrap(), Decimal::MAX);
        assert!(to_decimal(max96 + U256::from(1u8), 0).is_none());
    }
}
