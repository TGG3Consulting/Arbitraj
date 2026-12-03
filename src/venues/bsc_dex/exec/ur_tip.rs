use alloy::sol_types::{SolCall, SolValue};
use alloy_primitives::{address, b256, Address, Bytes, B256, U256};

use super::ur::{self, IUniversalRouter};

/// Deployed BSC runtimes with mandatory native TRANSFER (0x05) and checked ERC20 balance (0x0e).
/// Runtime and positive/negative transfer calls recorded on BSC block 0x82dedea.
/// Sourcify chain 56: Pancake Infinity UniversalRouter and Uniswap UniversalRouter.
pub(super) const ROUTERS: [(Address, B256); 2] = [
    (address!("d9c500dff816a1da21a48a732d3498bf09dc9aeb"),
     b256!("475a0fac42fef6f5939a066498de529e7b79906eccfbb147ace899c8d21a898b")),
    (address!("1906c1d672b88cd1b9ac7593301ca990f94eae07"),
     b256!("4899c516cf2f0b82251ab88630a9b326d1a2668855c553f9f5a0ea2de993e63b")),
];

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
    required_floor: U256,
    payee: Address,
    wei: U256,
) -> Option<Vec<u8>> {
    if !candidate(data) || required_floor.is_zero() || wei.is_zero() || wei >= ur::CONTRACT_BALANCE
        || payee == wallet || payee.as_slice()[..18].iter().all(|v| *v == 0)
    {
        return None;
    }
    let mut call = IUniversalRouter::executeCall::abi_decode_validate(data).ok()?;
    let (balance_check, swaps) = call.commands.split_last()?;
    if *balance_check != ur::BALANCE_CHECK_ERC20 || swaps.is_empty()
        || call.commands.len() != call.inputs.len()
        || !swaps.iter().all(|&op| matches!(op, ur::V2_SWAP_EXACT_IN | ur::V3_SWAP_EXACT_IN | ur::V4_SWAP))
        || call.abi_encode().as_slice() != data.as_ref()
    {
        return None;
    }
    let check = call.inputs.last_mut()?;
    let (owner, token, minimum) = <(Address, Address, U256)>::abi_decode_params_validate(check).ok()?;
    if owner != wallet || token.is_zero() || check.len() != 96 {
        return None;
    }
    *check = ur::balance_check(owner, token, minimum.max(required_floor));
    let mut commands = Vec::with_capacity(call.commands.len() + 1);
    commands.push(0x05);
    commands.extend_from_slice(&call.commands);
    call.commands = commands.into();
    call.inputs.insert(0, (Address::ZERO, payee, wei).abi_encode_params().into());
    Some(call.abi_encode())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::keccak256;
    use serde_json::Value;

    #[test]
    fn recorded_buy_and_sale_replay_the_exact_verified_call_bytes() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../tests/data/bsc_ur_tip/simulation.json"
        )).unwrap();
        for (raw, case) in [
            include_str!("../../../../tests/data/bsc_ur_tip/beldex-call.json"),
            include_str!("../../../../tests/data/bsc_ur_tip/mnsry-sell-call.json"),
        ].into_iter().zip(cases) {
            let tx: Value = serde_json::from_str(raw).unwrap();
            assert_eq!(tx["hash"], case["hash"]);
            let wallet: Address = tx["from"].as_str().unwrap().parse().unwrap();
            let payee: Address = case["payee"].as_str().unwrap().parse().unwrap();
            let router: Address = tx["to"].as_str().unwrap().parse().unwrap();
            let expected_hash: B256 = case["router_runtime_hash"].as_str().unwrap().parse().unwrap();
            assert!(ROUTERS.contains(&(router, expected_hash)));
            let data: Bytes = tx["input"].as_str().unwrap().parse().unwrap();
            let tip = U256::from_str_radix(case["tip_wei"].as_str().unwrap(), 10).unwrap();
            let floor = U256::from_str_radix(case["old_floor"].as_str().unwrap(), 10).unwrap();
            for (label, need) in [("tip", floor), ("higher_floor", floor + U256::ONE),
                                   ("impossible_floor", U256::MAX)] {
                let signed_data = with_payment(&data, wallet, need, payee, tip).unwrap();
                let hash: B256 = case[label]["calldata_keccak"].as_str().unwrap().parse().unwrap();
                assert_eq!(keccak256(&signed_data), hash);
                if label == "impossible_floor" {
                    assert_eq!(case[label]["eth_call"]["error"]["code"], 3);
                } else {
                    assert_eq!(case[label]["eth_call"]["result"], "0x");
                }
            }
            assert!(with_payment(&data, payee, floor, wallet, tip).is_none());
            let mut unsafe_swap = IUniversalRouter::executeCall::abi_decode_validate(&data).unwrap();
            let mut cmds = unsafe_swap.commands.to_vec();
            cmds[0] |= 0x80; // Allowing a failed swap would decouple payout from its outcome.
            unsafe_swap.commands = cmds.into();
            assert!(with_payment(&unsafe_swap.abi_encode().into(), wallet, floor, payee, tip).is_none());
        }
    }
}
