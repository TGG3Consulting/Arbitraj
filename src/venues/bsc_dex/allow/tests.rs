//! Решение 586 — экран «Разрешения» на записанных данных: ответы allowance(W, X) узла BSC из приёмки исполнителя v5
//! (tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json, блок 135328859: шесть токенов, W — кошелёк, X — исполнитель;
//! ответы с подменёнными слотами — и максимум 2^256−1, и метки слота). Проверяется: вызов чтения пары совпадает с
//! записанным eth_call байт в байт, разбор остатка (максимум — «без ограничения»), отзыв ERC-20 — approve(X, 0) на адрес
//! монеты, Permit2 — lockdown одной пары на адрес Permit2 (адрес Permit2 — dex.permit2 из config/first_run_dex.json).
use super::read::{IPermit2Lock, Pair, amount_of, call_of};
use super::revoke::call_data;
use super::spenders::Spender;
use crate::gateway::allowances::{AllowanceKind, RevokeReq};
use crate::venues::bsc_dex::node::abi::IERC20;
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use serde_json::Value;

/// Записанные eth_call allowance: (токен, владелец, получатель, вход, ответ).
fn recorded() -> Vec<(Address, Address, Address, Bytes, Bytes)> {
    let raw = include_str!("../../../../tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json");
    let all: Vec<Value> = serde_json::from_str(raw).unwrap();
    all.iter()
        .filter(|x| x["method"] == "eth_call")
        .filter_map(|x| {
            let input: Bytes = x["params"][0]["input"].as_str()?.parse().ok()?;
            let c = IERC20::allowanceCall::abi_decode(&input).ok()?;
            let to = x["params"][0]["to"].as_str()?.parse().ok()?;
            Some((to, c.owner, c.spender, input, x["result"].as_str()?.parse().ok()?))
        })
        .collect()
}

fn pair(token: Address, spender: Address) -> Pair {
    Pair { kind: AllowanceKind::Erc20, token, spender: Spender { addr: spender, role: "исполнитель кошелька".into(), permit2: false }, via: None }
}

#[test]
fn recorded_allowance_calls_and_answers() {
    let rows = recorded();
    assert_eq!(rows.len(), 12, "шесть токенов, по два ответа");
    let mut unlimited = 0;
    for (token, owner, spender, input, out) in &rows {
        assert_eq!(call_of(*owner, &pair(*token, *spender)), (*token, input.clone()));
        let (amount, max, exp) = amount_of(AllowanceKind::Erc20, &Ok(out.clone())).unwrap();
        assert!(!amount.is_zero());
        assert_eq!(max, amount == U256::MAX);
        assert_eq!(exp, None);
        unlimited += usize::from(max);
    }
    assert_eq!(unlimited, 6);
    assert_eq!(amount_of(AllowanceKind::Erc20, &Err("execution reverted".into())), None);
}

#[test]
fn revoke_calls_are_zero_approve_and_permit2_lockdown() {
    let (token, _, spender, ..) = recorded()[0].clone();
    let erc20 = RevokeReq { kind: AllowanceKind::Erc20, token, spender, via: None };
    let (to, data, _) = call_data(&erc20).unwrap();
    assert_eq!(to, token);
    let c = IERC20::approveCall::abi_decode(&data).unwrap();
    assert_eq!((c.spender, c.value), (spender, U256::ZERO));
    let profiles: Vec<Value> = serde_json::from_str(include_str!("../../../../config/first_run_dex.json")).unwrap();
    let permit2: Address = profiles
        .iter()
        .find_map(|p| p["settings"]["dex.permit2"].as_str())
        .unwrap()
        .parse()
        .unwrap();
    let p2 = RevokeReq { kind: AllowanceKind::Permit2, token, spender, via: Some(permit2) };
    let (to, data, _) = call_data(&p2).unwrap();
    assert_eq!(to, permit2);
    let l = IPermit2Lock::lockdownCall::abi_decode(&data).unwrap();
    assert_eq!(l.approvals.len(), 1);
    assert_eq!((l.approvals[0].token, l.approvals[0].spender), (token, spender));
    assert!(call_data(&RevokeReq { via: None, ..p2 }).is_none(), "без адреса Permit2 — отказ");
}
