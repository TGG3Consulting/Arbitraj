//! Решение 586 (доделка) — прежний исполнитель кошелька, «проверить адрес» и запрет под незавершённую сделку, на
//! настоящем хранилище (SQLite, settings_epoch.rs tests::ctx) и записанных адресах: прежний исполнитель — развёрнутый
//! ArbExecutor решения 132 (0x9ef5…f794), новый — исполнитель v5 приёмки BSC (0xd71e…393b, raw_rpc.json) и его шесть
//! токенов с ответами allowance; роутеры и Permit2 — config/first_run_dex.json.
use super::pairs::{self, Coins, Pair};
use super::read::{Facts, fill};
use super::revoke::guard;
use super::spenders::{self, Dex, Used};
use super::{hold, past};
use crate::gateway::allowances::{AllowanceKind, AllowanceList, AllowanceUse, OpenDeals, RevokeReq};
use crate::settings::accounts::migrate::Legacy;
use crate::settings::scope::Scope;
use crate::settings::store::Store;
use crate::storage::{db::Db, journal::Journal};
use crate::venues::bsc_dex::ctx::Ctx;
use crate::venues::bsc_dex::node::abi::IERC20;
use crate::venues::bsc_dex::pools::registry::Registry;
use crate::venues::bsc_dex::settings_epoch::tests::ctx;
use crate::venues::bsc_dex::tokens::Tokens;
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes};
use serde_json::{Value, json};

const OLD: &str = "0x9ef558a5d437718dde44e00990e0efb9976cf794";
const NEW: &str = "0xd71e2e0aa8ad437e9ff2a95452c9a2749d69393b";

fn a(s: &str) -> Address {
    s.parse().unwrap()
}

/// Записанные ответы allowance(кошелёк, исполнитель v5): токен и ответ.
fn recorded() -> Vec<(Address, Bytes)> {
    let raw = include_str!("../../../../tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json");
    let all: Vec<Value> = serde_json::from_str(raw).unwrap();
    all.iter()
        .filter(|x| x["method"] == "eth_call")
        .filter_map(|x| {
            let input: Bytes = x["params"][0]["input"].as_str()?.parse().ok()?;
            IERC20::allowanceCall::abi_decode(&input).ok()?;
            Some((x["params"][0]["to"].as_str()?.parse().ok()?, x["result"].as_str()?.parse().ok()?))
        })
        .collect()
}

/// Настройка профиля DEX из config/first_run_dex.json.
fn profile(id: &str, name: &str) -> Value {
    let all: Vec<Value> = serde_json::from_str(include_str!("../../../../config/first_run_dex.json")).unwrap();
    all.iter().find(|p| p["id"] == id).unwrap()["settings"][name].clone()
}

/// Кошелёк переноса, у которого исполнитель OLD заменён на NEW; в базе осталась настройка exec.executor_address (OLD),
/// которой в каталоге уже нет (решение 132). Возвращает окружение этого кошелька и папку базы.
async fn redeployed(tag: &str) -> (Ctx, std::path::PathBuf) {
    let mut c = ctx(tag).await;
    let dir = std::env::temp_dir().join(format!("arb-allow-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    db.call(|c| {
        c.execute(
            "INSERT INTO settings (name, scope, value, updated_at) VALUES ('exec.executor_address', 'global', ?1, 'x')",
            [json!(OLD).to_string()],
        )
    })
    .await
    .unwrap();
    let (changes, _) = tokio::sync::broadcast::channel(64);
    let (jtx, _) = tokio::sync::broadcast::channel(64);
    c.settings = Store::load(db.clone(), changes, Journal::new(db, jtx)).await.unwrap();
    c.settings.set("dex.chain", Scope::Venue("bsc_dex".into()), Some(json!("bsc")), "тест").await.unwrap();
    let l = Legacy {
        name: "BingX",
        secret: "bsc_dex.wallet_key",
        queue_key: "bsc_dex",
        executor: Some(OLD.into()),
        rows: &[],
    };
    let w = c.settings.accounts().migrate(true, l, "тест").await.unwrap().unwrap();
    c.settings.accounts().set_executor(&w.id, Some(NEW.into()), "тест").await.unwrap();
    c.account = Some(w.id);
    (c, dir)
}

#[tokio::test]
async fn former_executor_comes_from_wallet_history_and_is_not_in_use() {
    let (c, dir) = redeployed("past").await;
    let x = spenders::executors(&c).await.unwrap();
    assert_eq!(x.iter().map(|s| s.addr).collect::<Vec<_>>(), [a(NEW), a(OLD)]);
    assert_eq!(x[0].role, "исполнитель кошелька");
    assert!(x[1].role.starts_with("прежний исполнитель кошелька (запись 20"), "{}", x[1].role);
    // Остаток exec.executor_address в базе (настройки в каталоге нет) не делает старый адрес рабочим.
    assert!(c.settings.all().iter().any(|(n, _, v)| n == "exec.executor_address" && v == OLD));
    let (used, reg) = (Used::read(&c).unwrap(), Registry::default());
    assert!(used.has(&reg, a(NEW), None));
    assert!(!used.has(&reg, a(OLD), None));
    // Удалённый кошелёк: его исполнитель остаётся в истории; исполнитель другой площадки — не наш.
    let acc = c.settings.accounts();
    let id = c.account.clone().unwrap();
    acc.set_executor_at("base_dex", &id, Some(profile("uniswap_v2", "dex.router").as_str().unwrap().into()), "тест")
        .await
        .unwrap();
    acc.remove(&id, &[], "тест").await.unwrap();
    let all: Vec<Address> = past::of(&c).await.unwrap().into_iter().map(|p| p.addr).collect();
    assert_eq!(all, [a(NEW), a(OLD)]);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn list_marks_former_executor_and_revoke_is_held_by_open_deals() {
    let (c, dir) = redeployed("hold").await;
    let rows = recorded();
    let coins = Coins { spend: Vec::new(), known: rows.iter().map(|(t, _)| *t).collect() };
    let pairs = pairs::erc20(&[], &coins, &[], &spenders::executors(&c).await.unwrap());
    assert_eq!(pairs.len(), 12, "шесть токенов × текущий и прежний исполнитель");
    let raw: Vec<Result<Bytes, String>> = pairs
        .iter()
        .map(|p| Ok(rows.iter().find(|(t, _)| *t == p.token).unwrap().1.clone()))
        .collect();
    let (reg, tokens) = (Registry::default(), Tokens::default());
    let coin = rows[0].0;
    // Монета в незавершённой сделке: прежнему исполнителю это не мешает, введённому вручную адресу — мешает.
    let waits = OpenDeals { trading: None, coins: vec![(coin, "D1".into())] };
    let mut out = AllowanceList::default();
    let facts = Facts { reg: &reg, tokens: &tokens, used: Used::read(&c).unwrap(), open: waits.clone(), former: vec![a(OLD)], uses: &[] };
    fill(&mut out, &facts, &pairs, &raw);
    assert_eq!((out.checked, out.unread, out.rows.len()), (12, 0, 12));
    for r in &out.rows {
        assert_eq!((r.in_use, r.hold.is_some()), (r.spender == a(NEW), false), "{}", r.role);
    }
    let manual = a(profile("uniswap_v2", "dex.router").as_str().unwrap());
    let req = |spender: Address| RevokeReq { kind: AllowanceKind::Erc20, token: coin, spender, via: None };
    let no = OpenDeals::default();
    let trades = OpenDeals { trading: Some("D2".into()), coins: Vec::new() };
    for (spender, open, want) in [
        (a(OLD), &no, None),
        (a(OLD), &waits, None),
        (a(OLD), &trades, Some("D2")),
        (a(NEW), &no, Some("используется сейчас")),
        (manual, &no, None),
        (manual, &waits, Some("D1")),
    ] {
        let got = guard(&c, &reg, &req(spender), &|| open.clone()).await;
        match want {
            None => assert!(got.is_ok(), "{spender}: {got:?}"),
            Some(w) => assert!(got.unwrap_err().message.contains(w), "{spender}"),
        }
    }
    let via = RevokeReq { kind: AllowanceKind::Permit2, via: Some(manual), ..req(a(OLD)) };
    assert!(guard(&c, &reg, &via, &|| no.clone()).await.unwrap_err().message.contains("не Permit2"));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn previous_router_is_former_and_current_is_in_use() {
    let (c, dir) = redeployed("router").await;
    let id = format!("pancakeswap_v2{}", c.dex_suffix().unwrap().unwrap_or_default());
    let (was, now) = (profile("uniswap_v2", "dex.router"), profile("pancakeswap_ethereum", "dex.router"));
    let permit2 = profile("pancakeswap_ethereum", "dex.permit2");
    for (name, v) in [("dex.router", &was), ("dex.router", &now), ("dex.permit2", &permit2)] {
        c.settings.set(name, Scope::Dex(id.clone()), Some(v.clone()), "тест").await.unwrap();
    }
    let addr = |v: &Value| a(v.as_str().unwrap());
    let dex: Vec<Dex> = spenders::of_dex(&c, std::slice::from_ref(&id)).await.unwrap();
    let role = |v: &Value| dex[0].direct.iter().find(|s| s.addr == addr(v)).map(|s| s.role.clone());
    assert_eq!(role(&now), Some(format!("dex.router [{id}]")));
    assert_eq!(role(&was), Some(format!("dex.router [{id}] (было)")));
    assert_eq!(dex[0].inner.len(), 2, "внутри Permit2 — роутеры, сам Permit2 — нет");
    let used = Used::read(&c).unwrap();
    let reg = Registry::default();
    assert!(used.has(&reg, addr(&now), None) && used.has(&reg, addr(&now), Some(addr(&permit2))));
    assert!(!used.has(&reg, addr(&was), None));
    assert!(spenders::former(&c, addr(&was)).await.unwrap());
    assert_eq!(spenders::permit2(&c).await.unwrap(), [addr(&permit2)]);
    // Монета сделки — получателям DEX её маршрута; чужая DEX не читается.
    let token = recorded()[0].0;
    let u = AllowanceUse { token, dex: vec![id], ..Default::default() };
    let coins = Coins { spend: Vec::new(), known: vec![token] };
    let got: Vec<Pair> = pairs::erc20(std::slice::from_ref(&u), &coins, &dex, &[]);
    assert_eq!(got.len(), 3);
    assert!(pairs::erc20(&[AllowanceUse { dex: vec!["другая".into()], ..u }], &coins, &dex, &[]).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn address_check_reads_every_coin_directly_and_inside_permit2() {
    let known: Vec<Address> = recorded().into_iter().map(|(t, _)| t).collect();
    let permit2 = a(profile("uniswap_v2", "dex.permit2").as_str().unwrap());
    let p = pairs::check(&Coins { spend: Vec::new(), known }, a(OLD), &[permit2]);
    assert_eq!(p.len(), 12, "шесть монет: напрямую и внутри Permit2");
    assert!(p.iter().all(|p| p.spender.addr == a(OLD) && p.spender.role == "введён вручную"));
    assert_eq!(p.iter().filter(|p| p.via == Some(permit2) && p.kind == AllowanceKind::Permit2).count(), 6);
}

#[test]
fn addresses_inside_values_and_no_hold_without_deals() {
    let v = json!([format!("roles = {OLD} 0x{}", "ab".repeat(32)), {"x": NEW}, 7, "0x0000000000000000000000000000000000000000"]);
    assert_eq!(past::addresses(&v), [a(OLD), a(NEW)], "хеш и нулевой адрес — не получатели");
    assert_eq!(hold::why(&OpenDeals::default(), a(OLD), false), None);
}
