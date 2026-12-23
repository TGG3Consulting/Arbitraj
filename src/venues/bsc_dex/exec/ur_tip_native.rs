//! Файл: venues/bsc_dex/exec/ur_tip_native.rs
//! Что делает: решение 584, дополнение И (Н-И1) — какие шаги плана Universal Router ur_tip.rs (with_payment) пропускает
//! перед встроенной оплатой чаевых. Прежний план — только обмены V2_SWAP_EXACT_IN / V3_SWAP_EXACT_IN / V4_SWAP: решение
//! прежнее побайтно (ИИ2). Нативный шаг V4 / Infinity (exec/swap_v4_native.rs) добавляет группы команд, и они допустимы
//! ТОЛЬКО целиком и только с проверенными входами:
//! - «→UNWRAP→V4_SWAP»: [PERMIT2_TRANSFER_FROM?] UNWRAP_WETH V4_SWAP — PERMIT2_TRANSFER_FROM(обёртка закреплённых роутеров,
//!   ADDRESS_THIS, сумма), UNWRAP_WETH(ADDRESS_THIS, сумма);
//! - «V4_SWAP→WRAP»: V4_SWAP WRAP_ETH — WRAP_ETH(ADDRESS_THIS или кошелёк, сумма).
//!
//! Номера команд — точные байты (без FLAG_ALLOW_REVERT 0x80): Pancake Infinity UR (Commands.sol 1b6d479, сверено
//! критиком 584) и Uniswap UR — 0x02, 0x0b, 0x0c, 0x10. Обёртка — WETH9 обоих закреплённых роутеров BSC (ur_tip.rs ROUTERS):
//! WBNB 0xbb4CdB9C… — параметры развёртывания (Uniswap script/deployParameters/DeployBSC.s.sol#L11, PancakeSwap
//! script/deployParameters/mainnet/DeployBsc.s.sol#L24; exec/ur.rs шапка).
//! Кто вызывает: exec/ur_tip.rs (with_payment).
//! От чего зависит: exec/ur.rs (номера команд, ADDRESS_THIS).
//! Настройки: нет (закреплённые контракты матрицы чаевых, как ur_tip.rs).

use alloy::sol_types::SolValue;
use alloy_primitives::{Address, Bytes, U256, address};

use super::ur;

/// WETH9 закреплённых роутеров BSC (см. шапку).
const PINNED_WNATIVE: Address = address!("bb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c");

/// Что делает: шаги плана допустимы (см. шапку). Принимает: команды шагов, их входы (той же длины), кошелёк. Ошибок нет.
pub(super) fn steps_ok(steps: &[u8], inputs: &[Bytes], wallet: Address) -> bool {
    if steps.len() != inputs.len() {
        return false;
    }
    let mut i = 0;
    while i < steps.len() {
        match steps[i] {
            ur::V2_SWAP_EXACT_IN | ur::V3_SWAP_EXACT_IN => i += 1,
            ur::V4_SWAP => {
                if steps.get(i + 1) == Some(&ur::WRAP_ETH) {
                    if !wrap_ok(&inputs[i + 1], wallet) {
                        return false;
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            ur::PERMIT2_TRANSFER_FROM => {
                let group = steps.get(i + 1) == Some(&ur::UNWRAP_WETH) && steps.get(i + 2) == Some(&ur::V4_SWAP);
                if !(group && permit_ok(&inputs[i]) && unwrap_ok(&inputs[i + 1])) {
                    return false;
                }
                i += 2;
            }
            ur::UNWRAP_WETH => {
                if steps.get(i + 1) != Some(&ur::V4_SWAP) || !unwrap_ok(&inputs[i]) {
                    return false;
                }
                i += 1;
            }
            _ => return false,
        }
    }
    true
}

/// PERMIT2_TRANSFER_FROM(обёртка, ADDRESS_THIS, сумма < 2^160). Ошибок нет.
fn permit_ok(input: &Bytes) -> bool {
    input.len() == 96
        && <(Address, Address, U256)>::abi_decode_params_validate(input)
            .is_ok_and(|(t, r, a)| t == PINNED_WNATIVE && r == ur::ADDRESS_THIS && a >> 160usize == U256::ZERO)
}

/// UNWRAP_WETH(ADDRESS_THIS, минимум). Ошибок нет.
fn unwrap_ok(input: &Bytes) -> bool {
    input.len() == 64
        && <(Address, U256)>::abi_decode_params_validate(input).is_ok_and(|(r, _)| r == ur::ADDRESS_THIS)
}

/// WRAP_ETH(ADDRESS_THIS или кошелёк, сумма). Ошибок нет.
fn wrap_ok(input: &Bytes, wallet: Address) -> bool {
    input.len() == 64
        && <(Address, U256)>::abi_decode_params_validate(input)
            .is_ok_and(|(r, _)| r == ur::ADDRESS_THIS || r == wallet)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Прежние планы (только обмены) — да; нативные группы — только целиком и с верными входами.
    #[test]
    fn groups() {
        let w = Address::repeat_byte(0xa1);
        let sw = Bytes::from(vec![0u8; 32]);
        let permit = Bytes::from((PINNED_WNATIVE, ur::ADDRESS_THIS, U256::from(5u8)).abi_encode_params());
        let unwrap = ur::native(ur::ADDRESS_THIS, U256::from(5u8));
        let wrap = ur::native(w, ur::CONTRACT_BALANCE);
        assert!(steps_ok(&[ur::V3_SWAP_EXACT_IN, ur::V4_SWAP], &[sw.clone(), sw.clone()], w));
        assert!(steps_ok(&[ur::PERMIT2_TRANSFER_FROM, ur::UNWRAP_WETH, ur::V4_SWAP], &[permit.clone(), unwrap.clone(), sw.clone()], w));
        assert!(steps_ok(&[ur::V4_SWAP, ur::WRAP_ETH], &[sw.clone(), wrap.clone()], w));
        assert!(!steps_ok(&[ur::UNWRAP_WETH], std::slice::from_ref(&unwrap), w), "разворот без обмена V4");
        assert!(!steps_ok(&[ur::WRAP_ETH], std::slice::from_ref(&wrap), w), "оборот без обмена V4");
        let other = ur::native(Address::repeat_byte(9), ur::CONTRACT_BALANCE);
        assert!(!steps_ok(&[ur::V4_SWAP, ur::WRAP_ETH], &[sw.clone(), other], w), "оборот чужому");
        let bad = Bytes::from((Address::repeat_byte(3), ur::ADDRESS_THIS, U256::from(5u8)).abi_encode_params());
        assert!(!steps_ok(&[ur::PERMIT2_TRANSFER_FROM, ur::UNWRAP_WETH, ur::V4_SWAP], &[bad, unwrap, sw], w), "не обёртка");
        let flagged = ur::V4_SWAP | 0x80;
        assert!(!steps_ok(&[flagged, ur::WRAP_ETH], &[Bytes::from(vec![0u8; 32]), ur::native(w, ur::CONTRACT_BALANCE)], w), "FLAG_ALLOW_REVERT");
    }

    /// Запись BSC 19.12.2026 (ur.json, блок 140 279 587): dex.native_wrapped обеих DEX с Universal Router — закреплённая
    /// обёртка, dex.universal_router — из ROUTERS (keccak кода = закреплённый).
    #[test]
    fn pinned_matches_bsc_record() {
        let rec: serde_json::Value =
            serde_json::from_str(include_str!("../../../../tests/data/v4native_bsc_2026-12-19/ur.json")).unwrap();
        let val = |dex: &str, key: &str, f: &str| rec["DEX"][dex][key][f].as_str().unwrap().to_lowercase();
        for dex in ["uniswap-v4-bsc", "pancakeswap-infinity-clmm"] {
            assert_eq!(val(dex, "dex.native_wrapped", "значение").parse::<Address>().unwrap(), PINNED_WNATIVE, "{dex}");
            let router: Address = val(dex, "dex.universal_router", "значение").parse().unwrap();
            let hash = val(dex, "dex.universal_router", "keccak256_кода");
            assert!(super::super::ur_tip::ROUTERS.iter().any(|(a, h)| *a == router && format!("{h:#x}") == hash), "{dex}");
        }
    }

    /// ЗИ3: планы бота с нативным шагом и платежом (tip_pay_first / tip_recv_first), исполненные на коде роутеров BSC, — ровно
    /// то, что строит ur_tip.rs with_payment из плана без платежа.
    #[test]
    fn recorded_tips_are_with_payment() {
        use super::ur::IUniversalRouter::executeCall;
        use alloy::sol_types::SolCall;
        let mut n = 0;
        for calls in [
            include_str!("../../../../tests/data/v4_native_ur_bsc_uniswap_2026-12-23/calls.json"),
            include_str!("../../../../tests/data/v4_native_ur_bsc_infinity_2026-12-23/calls.json"),
        ] {
            let calls: Vec<serde_json::Value> = serde_json::from_str(calls).unwrap();
            for c in calls.iter().filter(|c| c["case"].as_str().unwrap().starts_with("tip_")) {
                let sent = alloy_primitives::hex::decode(c["input"].as_str().unwrap()).unwrap();
                let mut plan = executeCall::abi_decode(&sent).unwrap();
                let (_, payee, wei) = <(Address, Address, U256)>::abi_decode_params(&plan.inputs.remove(0)).unwrap();
                plan.commands = Bytes::copy_from_slice(&plan.commands[1..]);
                let (wallet, _, floor) =
                    <(Address, Address, U256)>::abi_decode_params(plan.inputs.last().unwrap()).unwrap();
                let data = Bytes::from(plan.abi_encode());
                let built = super::super::ur_tip::with_payment(&data, wallet, U256::ZERO, floor, payee, wei);
                assert_eq!(built.as_deref(), Some(&sent[..]), "{}", c["case"]);
                n += 1;
            }
        }
        assert!(n >= 12);
    }
}
