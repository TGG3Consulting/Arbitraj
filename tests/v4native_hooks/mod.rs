//! Файл: tests/v4native_hooks/mod.rs
//! Что делает: решение 617 — пулы с крючком записей executor_v7_hooks_*_live_2026-12-24: разбор пробы кодом бота
//! (check/pass_judge.rs) по записанным ответам узла, отпечатки их крючков (hook_idents_2026-12-24) и окружение с исполнителем
//! v7, сверенным на локальном узле.
//! Кто вызывает: tests/v4native_617_{hooks, hook_code}.rs.
//! От чего зависит: route_common, v4native_node, v4native_rec (подключает вызывающий).
#![allow(dead_code)]

use std::time::Duration;

use alloy_primitives::{Address, B256, U256};
use serde_json::{Value, json};
use tokio::time::Instant;
use zeroize::Zeroizing;

use arb::core::types::PoolRef;
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::hook_code::Ident;
use arb::venues::bsc_dex::check::pass_clock::{Bound, Clock};
use arb::venues::bsc_dex::check::pass_judge::{self, Outcome, Side as Probe};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::ctx::BSC_ID;
use arb::venues::bsc_dex::exec::executor::code::{self, Version};
use arb::venues::bsc_dex::exec::executor::{code_v7, entry};
use arb::venues::bsc_dex::exec::native_warm;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::hooks;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::v4_native_gate::SWITCH;
use arb::venues::bsc_dex::wallet::signer;

use super::v4native_node::{Node, set};
use super::v4native_rec::{self, adr, json as file, txt};
use super::route_common;

pub const NETS: [&str; 4] = ["ethereum", "base", "arbitrum", "bsc"];
/// id DEX пулов записи (v4native_rec::entry).
pub const DEX: &str = "x-584-rec";
/// Не проходят: цена по вызывающему; продажа отвергнута крючком (два).
pub const CLOSED: [&str; 3] = ["0x06aaefa9", "0x29bb76ca", "0x36b249bd"];

pub fn dir(net: &str) -> String {
    format!("tests/data/executor_v7_hooks_{net}_live_2026-12-24")
}

/// Пул записи: строка pools.json, вид, итог разбора пробы, «получено = кредит события Swap» по сторонам.
pub struct Pool {
    pub row: Value,
    pub outcome: Outcome,
    pub credit: Vec<Option<bool>>,
}

/// Пулы записи сети. dex.quoter_max_diff_pct — 0: у прошедших получено равно квотеру до единицы.
pub fn pools(net: &str) -> Vec<Pool> {
    let (sum, calls) = (file(&format!("{}/summary.json", dir(net))), file(&format!("{}/calls.json", dir(net))));
    let (sum, calls) = (sum.as_array().unwrap(), calls.as_array().unwrap());
    let result = |i: usize| -> CallResult {
        let c = &calls[i];
        let mut v = json!({"status": format!("{:#x}", c["status"].as_u64().unwrap()), "returnData": c["returnData"],
            "gasUsed": format!("{:#x}", c["gasUsed"].as_u64().unwrap())});
        if c["error"].is_object() {
            v["error"] = c["error"].clone();
        }
        serde_json::from_value(v).unwrap()
    };
    let dec = |v: &Value| v.as_str().and_then(|s| U256::from_str_radix(s, 10).ok());
    let mut out = Vec::new();
    for row in file(&format!("{}/pools.json", dir(net)))["chosen"].as_array().unwrap() {
        let at = |case: &str| sum.iter().position(|r| r["case"] == case && r["pool_id"] == row["pool_id"]).unwrap();
        let (a, b) = (at("a"), at("b"));
        assert_eq!((&calls[a]["pool_id"], &calls[b]["case"]), (&row["pool_id"], &json!("b")));
        let (ra, rb) = (result(a), result(b));
        let left = |i: usize| [dec(&sum[i]["x_left"]["usdt"]), dec(&sum[i]["x_left"]["coin"])];
        let buy = Probe { name: "покупка", swap: &ra, quoted: dec(&sum[a]["quoter_out"]), left: left(a) };
        let sell = Probe { name: "продажа", swap: &rb, quoted: dec(&sum[b]["quoter_out_after_a"]), left: left(b) };
        let outcome = pass_judge::judge(&buy, Some(&sell), adr(&row["hooks"]), Default::default());
        let credit = [a, b].map(|i| sum[i]["got_eq_swap_credit"].as_bool()).to_vec();
        out.push(Pool { row: row.clone(), outcome, credit });
    }
    out
}

pub fn id(p: &Pool) -> &str {
    &txt(&p.row["pool_id"])[..10]
}

/// Окружение: кошелёк «проб» с исполнителем v7, сверенным фоном на локальном узле; DEX записи с включателем.
pub async fn setup(x: Address) -> (Parts, Node) {
    let p = route_common::parts().await;
    let n = Node::start().await;
    n.attach(&p.ctx).await;
    let kdf = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
    let pw = || Zeroizing::new("pw".to_string());
    p.ctx.vault.create(pw(), kdf).await.unwrap();
    // Ключ примера EIP-155 (https://eips.ethereum.org/EIPS/eip-155).
    let key = Zeroizing::new(format!("0x{}", "46".repeat(32)));
    p.ctx.vault.change(pw(), "wallet.test.key", Some(key), kdf).await.unwrap();
    route_common::executor(&p, &format!("{x:#x}")).await;
    let venue = || Scope::Venue("bsc_dex".into());
    set(&p, SWITCH, Scope::Dex(DEX.into()), json!(true)).await;
    set(&p, "dex.native_wrapped", venue(), json!(route_common::WBNB)).await;
    set(&p, "dex.verify_batch", venue(), json!(20)).await;
    set(&p, "dex.deadline_s", venue(), json!(60)).await;
    let a = p.ctx.settings.accounts();
    let id = a.wallets().into_iter().find(|w| w.name == "тест").unwrap().id;
    a.set_executor_version_at(BSC_ID, &id, &format!("{x:#x}"), Some("v7".into()), None, "тест").await.unwrap();
    n.code(x, code::runtime_of(Version::V7).unwrap());
    n.code(x.create(1), code_v7::engine().unwrap());
    n.code(x.create(2), code_v7::module().unwrap());
    for (i, a) in [signer::address(&p.ctx).unwrap(), route_common::WBNB, x.create(1), x.create(2)].into_iter().enumerate() {
        n.slot(x, i as u8, a);
    }
    assert!(!native_warm::once(&p.ctx).await, "исполнитель v7 сверен");
    (p, n)
}

/// Запись реестра по пулу записи, с крючком.
pub fn pool_entry(p: &Parts, row: &Value) -> Entry {
    let base = p.quoting().reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    let mut e = v4native_rec::entry(&base, row);
    e.pool.hooks = e.key.as_ref().map(hooks::info);
    e
}

/// Отпечатки крючков записи сети.
pub fn idents(net: &str) -> Vec<Ident> {
    let word = |v: &Value| txt(v).parse::<B256>().unwrap();
    let of = |i: &Value| Ident {
        hook: adr(&i["hook"]),
        code: word(&i["code"]),
        implementation: adr(&i["implementation"]),
        beacon: adr(&i["beacon"]),
        logic: word(&i["logic"]),
    };
    file("tests/data/hook_idents_2026-12-24/idents.json")[net].as_array().unwrap().iter().map(of).collect()
}

/// Привязка факта, снятого `age` назад; интервал проб — час, срок — два.
pub fn bound(ident: Ident, age: Duration) -> Option<Bound> {
    CLOCK.every(HOUR);
    Some(Bound { clock: CLOCK, ident, at: Instant::now().checked_sub(age).unwrap() })
}

/// Допуск: fits и fits_ok — одно.
pub fn open(p: &Parts, e: &Entry) -> bool {
    let ok = entry::fits(&p.ctx, e).is_ok();
    assert_eq!(entry::fits_ok(&p.ctx, e), ok, "fits_ok ≠ fits");
    ok
}

/// Часы проб рынка BSC.
pub const CLOCK: Clock = Clock { venue: BSC_ID, universe: false };
pub const HOUR: Duration = Duration::from_secs(3600);
