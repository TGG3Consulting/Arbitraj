use alloy::sol_types::{SolCall, SolValue};
use alloy_primitives::{Address, B256, Bytes, U256, address, b256};

use super::ur::{self, IUniversalRouter};

/// Deployed BSC runtimes with mandatory native TRANSFER (0x05) and checked ERC20 balance (0x0e).
/// Runtime and positive/negative transfer calls recorded on BSC block 0x82dedea.
/// Sourcify chain 56: Pancake Infinity UniversalRouter and Uniswap UniversalRouter.
pub(super) const ROUTERS: [(Address, B256); 2] = [
    (
        address!("d9c500dff816a1da21a48a732d3498bf09dc9aeb"),
        b256!("475a0fac42fef6f5939a066498de529e7b79906eccfbb147ace899c8d21a898b"),
    ),
    (
        address!("1906c1d672b88cd1b9ac7593301ca990f94eae07"),
        b256!("4899c516cf2f0b82251ab88630a9b326d1a2668855c553f9f5a0ea2de993e63b"),
    ),
];

/// Immutable BSC CREATE2 deployment of contracts/BscBloxrouteTipForwarder.sol.
/// Keep this identity for old receipts even if the provider later changes its fee mechanism.
pub(crate) const FORWARDER: Address = address!("274a991c5085d63daf4d6405cd76fc62300ea8d1");
pub(super) const FORWARDER_RUNTIME: B256 =
    b256!("76cb0b34a0a9a4bd3499a643cc9c2ce585325f83d3e74428ff4ead8f6b9e51d7");

pub(crate) fn pinned_router(address: Address) -> bool {
    ROUTERS.iter().any(|(router, _)| address == *router)
}

pub(super) fn candidate(data: &Bytes) -> bool {
    data.len() <= 16 * 1024 && data.starts_with(&IUniversalRouter::executeCall::SELECTOR)
}

/// Signer-worker only. Paying the exact msg.value first leaves the original router
/// token balances intact. The final wallet balance floor enforces swap admission even
/// when a pool settles fee-on-transfer tokens. No allow-revert bit or subplan is accepted.
pub(super) fn with_payment(
    data: &Bytes,
    wallet: Address,
    original_value: U256,
    required_floor: U256,
    payee: Address,
    wei: U256,
) -> Option<Vec<u8>> {
    if !candidate(data)
        || required_floor.is_zero()
        || wei.is_zero()
        || wei >= ur::CONTRACT_BALANCE
        || payee == wallet
        || payee.as_slice()[..18].iter().all(|v| *v == 0)
    {
        return None;
    }
    let mut call = IUniversalRouter::executeCall::abi_decode_validate(data).ok()?;
    let (&output_command, steps) = call.commands.split_last()?;
    if call.commands.len() != call.inputs.len() || call.abi_encode().as_slice() != data.as_ref() {
        return None;
    }
    let swaps = if original_value.is_zero() {
        steps
    } else {
        let (&wrap, swaps) = steps.split_first()?;
        let encoded = call.inputs.first()?;
        let (recipient, amount) = <(Address, U256)>::abi_decode_params_validate(encoded).ok()?;
        if wrap != ur::WRAP_ETH
            || recipient != ur::ADDRESS_THIS
            || amount != original_value
            || amount >= ur::CONTRACT_BALANCE
            || encoded.len() != 64
        {
            return None;
        }
        swaps
    };
    if swaps.is_empty()
        || !swaps.iter().all(|&op| {
            matches!(
                op,
                ur::V2_SWAP_EXACT_IN | ur::V3_SWAP_EXACT_IN | ur::V4_SWAP
            )
        })
    {
        return None;
    }
    let check = call.inputs.last_mut()?;
    *check = match output_command {
        ur::BALANCE_CHECK_ERC20 => {
            let (owner, token, minimum) =
                <(Address, Address, U256)>::abi_decode_params_validate(check).ok()?;
            if owner != wallet || token.is_zero() || check.len() != 96 {
                return None;
            }
            ur::balance_check(owner, token, minimum.max(required_floor))
        }
        ur::UNWRAP_WETH if original_value.is_zero() => {
            let (owner, minimum) = <(Address, U256)>::abi_decode_params_validate(check).ok()?;
            if owner != wallet || check.len() != 64 {
                return None;
            }
            ur::native(owner, minimum.max(required_floor))
        }
        _ => return None,
    };
    let mut commands = Vec::with_capacity(call.commands.len() + 1);
    commands.push(0x05);
    commands.extend_from_slice(&call.commands);
    call.commands = commands.into();
    call.inputs
        .insert(0, (Address::ZERO, payee, wei).abi_encode_params().into());
    Some(call.abi_encode())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::keccak256;
    use serde_json::Value;

    #[test]
    fn forwarded_payment_uses_the_immutable_ci_deployment() {
        let descriptor: Value = serde_json::from_str(include_str!(
            "../../../../tests/data/bsc_ur_tip/bloxroute-forwarder.json"
        ))
        .unwrap();
        let deployed: Address = descriptor["address"].as_str().unwrap().parse().unwrap();
        let runtime: B256 = descriptor["runtimeHash"].as_str().unwrap().parse().unwrap();
        let payee: Address = descriptor["beneficiary"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            (deployed, runtime, payee),
            (
                FORWARDER,
                FORWARDER_RUNTIME,
                super::super::atomic_tip::BLOXROUTE
            )
        );
    }

    #[test]
    fn recorded_buy_and_sale_replay_the_exact_verified_call_bytes() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../tests/data/bsc_ur_tip/simulation.json"
        ))
        .unwrap();
        for (raw, case) in [
            include_str!("../../../../tests/data/bsc_ur_tip/beldex-call.json"),
            include_str!("../../../../tests/data/bsc_ur_tip/mnsry-sell-call.json"),
        ]
        .into_iter()
        .zip(cases)
        {
            let tx: Value = serde_json::from_str(raw).unwrap();
            assert_eq!(tx["hash"], case["hash"]);
            let wallet: Address = tx["from"].as_str().unwrap().parse().unwrap();
            let payee: Address = case["payee"].as_str().unwrap().parse().unwrap();
            let router: Address = tx["to"].as_str().unwrap().parse().unwrap();
            let expected_hash: B256 = case["router_runtime_hash"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            assert!(ROUTERS.contains(&(router, expected_hash)));
            let data: Bytes = tx["input"].as_str().unwrap().parse().unwrap();
            let tip = U256::from_str_radix(case["tip_wei"].as_str().unwrap(), 10).unwrap();
            let floor = U256::from_str_radix(case["old_floor"].as_str().unwrap(), 10).unwrap();
            for (label, need) in [
                ("tip", floor),
                ("higher_floor", floor + U256::ONE),
                ("impossible_floor", U256::MAX),
            ] {
                let signed_data =
                    with_payment(&data, wallet, U256::ZERO, need, payee, tip).unwrap();
                let hash: B256 = case[label]["calldata_keccak"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                assert_eq!(keccak256(&signed_data), hash);
                if label == "impossible_floor" {
                    assert_eq!(case[label]["eth_call"]["error"]["code"], 3);
                } else {
                    assert_eq!(case[label]["eth_call"]["result"], "0x");
                }
            }
            assert!(with_payment(&data, payee, U256::ZERO, floor, wallet, tip).is_none());
            let mut unsafe_swap =
                IUniversalRouter::executeCall::abi_decode_validate(&data).unwrap();
            let mut cmds = unsafe_swap.commands.to_vec();
            cmds[0] |= 0x80; // Allowing a failed swap would decouple payout from its outcome.
            unsafe_swap.commands = cmds.into();
            assert!(
                with_payment(
                    &unsafe_swap.abi_encode().into(),
                    wallet,
                    U256::ZERO,
                    floor,
                    payee,
                    tip
                )
                .is_none()
            );
        }
    }

    #[test]
    fn archived_native_wrap_and_unwrap_keep_input_and_prove_payment_and_rollback() {
        let archive: Value = serde_json::from_str(include_str!(
            "../../../../tests/data/native_2026-10-25/arb_native_responses_2_2026-10-25.json"
        ))
        .unwrap();
        let proof: Value = serde_json::from_str(include_str!(
            "../../../../tests/data/bsc_ur_tip/native-simulation.json"
        ))
        .unwrap();
        assert_eq!(proof["block"], archive["block"]);
        let simulation = archive["results"].as_array().unwrap().last().unwrap();
        let calls = simulation["request"]["params"][0]["blockStateCalls"][0]["calls"]
            .as_array()
            .unwrap();
        let tip = U256::from_str_radix(proof["tip_wei"].as_str().unwrap(), 10).unwrap();
        let payee: Address = proof["payee"].as_str().unwrap().parse().unwrap();
        for (i, call) in calls
            .iter()
            .filter(|v| v["input"].as_str().unwrap().starts_with("0x3593564c"))
            .enumerate()
        {
            let data: Bytes = call["input"].as_str().unwrap().parse().unwrap();
            let wallet: Address = call["from"].as_str().unwrap().parse().unwrap();
            let value = U256::from_str_radix(
                call["value"]
                    .as_str()
                    .unwrap_or("0x0")
                    .trim_start_matches("0x"),
                16,
            )
            .unwrap();
            let r = &proof["runs"]["bare"][i];
            assert_eq!(r["status"], "0x1");
            assert!(r["payee_transfers"].as_array().unwrap().is_empty());
            let minimum = U256::from_str_radix(r["original_floor"].as_str().unwrap(), 10).unwrap();
            let wrong_value = if value.is_zero() {
                U256::ONE
            } else {
                value - U256::ONE
            };
            assert!(with_payment(&data, wallet, wrong_value, minimum, payee, tip).is_none());
            for (label, floor) in [("pay", minimum + U256::ONE), ("impossible", U256::MAX)] {
                let signed = with_payment(&data, wallet, value, floor, payee, tip).unwrap();
                let recorded = &proof["runs"][label][i];
                let hash: B256 = recorded["calldata_keccak"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                assert_eq!(keccak256(signed), hash);
                if label == "pay" {
                    assert_eq!(recorded["status"], "0x1");
                    assert_eq!(recorded["payee_transfers"].as_array().unwrap().len(), 1);
                    assert_eq!(recorded["payee_transfers"][0]["wei"], proof["tip_wei"]);
                } else {
                    assert_eq!(recorded["status"], "0x0");
                    assert!(recorded["payee_transfers"].as_array().unwrap().is_empty());
                }
            }
        }
    }
}
