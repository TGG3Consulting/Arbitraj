//! Решение 586 — экран «Разрешения» на записанных данных: ответы allowance(W, X) узла BSC из приёмки исполнителя v5
//! (tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json, блок 135328859: шесть токенов, W — кошелёк, X — исполнитель;
//! ответы с подменёнными слотами — и максимум 2^256−1, и метки слота). Проверяется: вызов чтения пары совпадает с
//! записанным eth_call байт в байт, разбор остатка (максимум — «без ограничения»), отзыв ERC-20 — approve(X, 0) на адрес
//! монеты, Permit2 — lockdown одной пары на адрес Permit2 (адрес Permit2 — dex.permit2 из config/first_run_dex.json);
//! порядок полей lockdown — симуляцией на обоих Permit2 BSC; «без ограничения» — сравнением с выпуском монеты
//! (tests/data/allowances_586_2026-12-23).
use super::read::{IPermit2Lock, amount_of, call_of};
use super::revoke::{CAP_WORD, call_data, risen};
use super::supply;
use crate::gateway::allowances::{AllowanceKind, AllowanceRow, RevokeReq};
use crate::venues::bsc_dex::node::abi::IERC20;
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use serde_json::{Value, json};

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

#[test]
fn recorded_allowance_calls_and_answers() {
    let rows = recorded();
    assert_eq!(rows.len(), 12, "шесть токенов, по два ответа");
    let mut unlimited = 0;
    for (token, owner, spender, input, out) in &rows {
        assert_eq!(call_of(*owner, *token, *spender, None), (*token, input.clone()));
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
    let erc20 = RevokeReq { kind: AllowanceKind::Erc20, token, spender, via: None, max_gas_price_wei: None };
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
    let p2 = RevokeReq { kind: AllowanceKind::Permit2, token, spender, via: Some(permit2), max_gas_price_wei: None };
    let (to, data, _) = call_data(&p2).unwrap();
    assert_eq!(to, permit2);
    let l = IPermit2Lock::lockdownCall::abi_decode(&data).unwrap();
    assert_eq!(l.approvals.len(), 1);
    assert_eq!((l.approvals[0].token, l.approvals[0].spender), (token, spender));
    assert!(call_data(&RevokeReq { via: None, ..p2 }).is_none(), "без адреса Permit2 — отказ");
}

/// Записи eth_simulateV1 публичного узла BSC (tests/data/allowances_586_2026-12-23/README.md).
fn lockdowns() -> [Value; 2] {
    [
        include_str!("../../../../tests/data/allowances_586_2026-12-23/permit2_uniswap.json"),
        include_str!("../../../../tests/data/allowances_586_2026-12-23/permit2_pancakeswap.json"),
    ]
    .map(|s| serde_json::from_str(s).unwrap())
}

#[test]
fn recorded_lockdown_clears_the_pair_only_in_token_spender_order() {
    for x in lockdowns() {
        let a = |k: &str| x[k].as_str().unwrap().parse::<Address>().unwrap();
        let (permit2, owner, token, spender) = (a("permit2"), a("owner"), a("token"), a("spender"));
        let run = |kind: &str| {
            let c = &x["calls"][kind];
            let sent: Vec<Bytes> = (0..3usize)
                .map(|i| c["params"][0]["blockStateCalls"][0]["calls"][i]["input"].as_str().unwrap().parse().unwrap())
                .collect();
            let left: Vec<U256> = [0usize, 2]
                .map(|i| {
                    let r = &c["result"][0]["calls"][i];
                    assert_eq!(r["status"], "0x1");
                    let raw = r["returnData"].as_str().unwrap().parse::<Bytes>().unwrap();
                    amount_of(AllowanceKind::Permit2, &Ok(raw)).unwrap().0
                })
                .to_vec();
            assert_eq!(c["result"][0]["calls"][1]["status"], "0x1", "lockdown прошёл");
            (sent, left)
        };
        let req = |token, spender| RevokeReq { kind: AllowanceKind::Permit2, token, spender, via: Some(permit2), max_gas_price_wei: None };
        // Отправленное в записи — байт в байт то, что строит бот.
        let (sent, left) = run("token_spender");
        assert_eq!(call_of(owner, token, spender, Some(permit2)), (permit2, sent[0].clone()));
        assert_eq!(call_data(&req(token, spender)).unwrap().1, sent[1]);
        assert!(!left[0].is_zero() && left[1].is_zero(), "до — есть, после — 0");
        let (sent, left) = run("swapped");
        assert_eq!(call_data(&req(spender, token)).unwrap().1, sent[1]);
        assert!(!left[0].is_zero() && left[0] == left[1], "переставленные поля разрешение не трогают");
    }
}

#[test]
fn unlimited_is_more_than_the_whole_supply() {
    let raw = include_str!("../../../../tests/data/allowances_586_2026-12-23/supply.json");
    let all: Vec<Value> = serde_json::from_str(raw).unwrap();
    let mut seen = Vec::new();
    for x in &all {
        let token: Address = x["token"].as_str().unwrap().parse().unwrap();
        let out = |i: usize| Ok::<Bytes, String>(x["calls"][i]["result"].as_str().unwrap().parse().unwrap());
        for (i, (to, data)) in supply::calls(token).into_iter().enumerate() {
            let p = &x["calls"][i + 1]["params"][0];
            assert_eq!((p["to"].as_str().unwrap().parse::<Address>().unwrap(), p["input"].as_str().unwrap()), (to, data.to_string().as_str()));
        }
        let (amount, max, _) = amount_of(AllowanceKind::Erc20, &out(0)).unwrap();
        assert!(!max, "ни одна запись не равна максимуму uint256");
        let row = json!({"kind": "erc20", "token": token, "spender": x["spender"], "role": "", "amount": amount.to_string(),
            "unlimited": max, "supply_unread": false, "in_use": false});
        let mut rows: Vec<AllowanceRow> = vec![serde_json::from_value(row).unwrap()];
        supply::apply(&mut rows, token, &Err("execution reverted".into()), &out(2));
        assert!(!rows[0].unlimited && rows[0].supply_unread, "выпуск не прочитан — число и отметка");
        // Выпуск 0 — сравнить не с чем: число и отметка; узел не ответил на всю пачку — то же, список остаётся.
        supply::apply(&mut rows, token, &Ok(Bytes::from([0u8; 32])), &out(2));
        assert!(!rows[0].unlimited && rows[0].supply_unread && rows[0].coins.is_some());
        let tokens = supply::tokens(&rows);
        supply::settle(&mut rows, &tokens, Err("узел не ответил".into()));
        assert!(!rows[0].unlimited && rows[0].supply_unread && rows[0].coins.is_none());
        assert_eq!(rows[0].amount, amount.to_string());
        supply::apply(&mut rows, token, &out(1), &out(2));
        assert!(!rows[0].supply_unread);
        seen.push((rows[0].unlimited, rows[0].coins.clone()));
    }
    // USDT BSC: максимум минус потраченное; малая сумма; UNI: 2^96 − 1 при выпуске 10^27.
    assert_eq!(seen.iter().map(|s| s.0).collect::<Vec<_>>(), [true, false, true]);
    assert_eq!(seen[1].1.as_deref(), Some("0.743036658269232273"));
    assert_eq!(seen[2].1.as_deref(), Some("79228162514.264337593543950335"));
}

/// Отказ отправителя по пределу цены узнаётся по слову из exec/txs.rs — оно там должно быть.
#[tokio::test]
async fn gas_growth_refusal_is_in_plain_words() {
    assert!(include_str!("../exec/txs.rs").contains(&format!("выше предела пары {CAP_WORD}")));
    let c = crate::venues::bsc_dex::settings_epoch::tests::ctx("risen").await;
    let e = risen(&c, U256::from(21_500_000_000u64), U256::from(20_000_000_000u64));
    assert_eq!(e.message, "газ вырос, оцените заново: сейчас 21.5 Gwei, ваш предел 20 Gwei — отзыв не отправлен");
}
