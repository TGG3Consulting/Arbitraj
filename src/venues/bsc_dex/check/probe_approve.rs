//! Файл: venues/bsc_dex/check/probe_approve.rs
//! Что делает: решение 605 (суд, вариант Б) — своя причина отказа пробной продажи, когда откатился сам approve с
//! ограниченной суммой (dex.approve_unlimited = нет): «монета не принимает ограниченное разрешение». Разрешение, которое
//! токен даёт сам, проба не запрашивает (wallet/approve_sim.rs) — сюда доходит только нехватка allowance.
//! Кто вызывает: check/probe.rs run. От чего зависит: check/simulate.rs, check/probe.rs (SellMiss), node/abi.rs.
//! Настроек нет (имя dex.approve_unlimited — в тексте).

use alloy::sol_types::SolCall;
use alloy_primitives::U256;

use super::super::node::abi::IERC20;
use super::probe::SellMiss;
use super::simulate::{Call, CallResult};

/// Причина отказа с учётом разрешений. Принимает: вызовы разрешений продажи, их итоги, итог пробной продажи.
/// Возвращает: итог; у отката ограниченного approve — SellMiss с его причиной. Ошибок иных нет.
pub(super) fn explain<T>(calls: &[Call], got: &[CallResult], sold: Result<T, SellMiss>) -> Result<T, SellMiss> {
    sold.map_err(|miss| {
        let limited = calls.iter().zip(got).find_map(|(c, r)| {
            let a = IERC20::approveCall::abi_decode(&c.input).ok()?;
            (!r.ok() && !a.value.is_zero() && a.value != U256::MAX).then(|| (a.value, r.why()))
        });
        match limited {
            None => miss,
            Some((value, why)) => SellMiss {
                reverted: true,
                why: format!("монета не принимает ограниченное разрешение: approve на {value} откатился ({why}) — нужна dex.approve_unlimited = да"),
            },
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Запись узла Base: у токена LFI (Doppler) approve(Permit2, 1000) откатился, approve(Permit2, максимум) прошёл.
    #[test]
    fn limited_approve_is_named_on_record() {
        let text = include_str!("../../../../tests/data/ladder_path/limited_approve_base.json");
        let rec: Value = serde_json::from_str(text).unwrap();
        let sent = rec["request"][0]["blockStateCalls"][0]["calls"].as_array().unwrap();
        let calls: Vec<Call> = sent
            .iter()
            .map(|c| Call {
                from: c["from"].as_str().unwrap().parse().unwrap(),
                to: c["to"].as_str().unwrap().parse().unwrap(),
                input: c["input"].as_str().unwrap().parse().unwrap(),
            })
            .collect();
        let got: Vec<CallResult> = serde_json::from_value(rec["calls"].clone()).unwrap();
        let miss = || Err::<(), _>(SellMiss { reverted: false, why: "прочее".into() });
        let limited = explain(&calls[..1], &got[..1], miss()).unwrap_err();
        assert!(limited.reverted && limited.why.contains("монета не принимает ограниченное разрешение"), "{}", limited.why);
        let max = explain(&calls[1..2], &got[1..2], miss()).unwrap_err();
        assert_eq!(max.why, "прочее");
    }
}
