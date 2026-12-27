//! Файл: venues/bsc_dex/exec/module/tests.rs
//! Что проверяет: решение 610 на каждой строке справочника «Первый запуск» с модулем бота: данные транзакции создания =
//! байткод сборки + аргументы, и симуляция создания на записи публичного узла (tests/data/module_deploy_2026-12-23,
//! eth_simulateV1) дала ровно ожидаемый код; отказы — чужая сеть, не заданный аргумент (имя настройки), значение не из
//! справочника, уже записанный модуль, другой SHA-256, нет предела цены газа. Окружение — settings_epoch_tests.rs ctx
//! (настоящая SQLite). Моков нет. Решения 704, 705: EtherVista и Ring — та же сверка по tests/data/eth_modules_2026-12-27.json,
//! смена вида при записи модуля, вызовы запаса ETH.

use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use serde_json::{Value, json};

use super::code::{SPECS, built};
use super::{args, deploy, reserve};
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::modules::{ModuleDeployReq, ModuleReserveReq};
use crate::settings::scope::Scope;
use crate::venues::bsc_dex::ctx::Ctx;
use crate::venues::bsc_dex::settings_epoch::tests::ctx;

const DEX: &str = "module-610";

/// Записанные симуляции создания. Паника — записи нет.
fn records() -> Vec<Value> {
    let text = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/module_deploy_2026-12-23/deploy.json"));
    let mut all: Vec<Value> = serde_json::from_str(text).unwrap();
    // Решения 704, 705: EtherVista и Ring (scripts/record_eth_modules_1227.py).
    let text = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/eth_modules_2026-12-27.json"));
    let more: Value = serde_json::from_str(text).unwrap();
    all.extend(more["deploys"].as_array().unwrap().iter().cloned());
    all
}

/// Кошелёк размещения записи (решение 704: владелец запаса EtherVista). None — модулю он не нужен.
fn wallet(r: &Value) -> Option<Address> {
    r["wallet"].as_str().map(|a| a.parse().unwrap())
}

async fn set(c: &Ctx, name: &str, scope: Scope, value: Option<Value>) {
    c.settings.set(name, scope, value, "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
}

/// Окружение площадки сети `chain` с настройками строки справочника записи `r` (без адреса и хеша модуля).
async fn scene(r: &Value, chain: u64) -> Ctx {
    let c = ctx("module").await;
    let venue = || Scope::Venue(c.place.id.into());
    set(&c, "dex.evm_chain_id", venue(), Some(json!(chain))).await;
    let ethereum = r["chain_id"] == 1;
    let wrapped = if ethereum { "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2" } else { "0x4200000000000000000000000000000000000006" };
    set(&c, "dex.native_wrapped", venue(), Some(json!(wrapped))).await;
    let rows: Vec<Value> = serde_json::from_str(include_str!("../../../../../config/first_run_dex.json")).unwrap();
    let row = rows.iter().find(|x| x["id"] == r["id"] && x["network"] == r["network"]).expect("строка справочника");
    for (name, value) in row["settings"].as_object().unwrap() {
        // У Ring dex.router справочника — официальный роутер, а не модуль (решение 705).
        let official = name == "dex.router" && r["kind"] == "ring_few_v5";
        let used = ["dex.kind", "dex.factory", "dex.few_factory", "dex.quoter", "dex.pool_manager", "dex.launch_roles", "dex.module_runtime_hashes"];
        if official || used.contains(&name.as_str()) {
            set(&c, name, Scope::Dex(DEX.into()), Some(value.clone())).await;
        }
    }
    c
}

#[tokio::test]
async fn creation_is_bytecode_with_arguments_and_gives_the_expected_code() {
    let all = records();
    for s in SPECS {
        assert!(all.iter().any(|r| r["kind"] == s.kind), "{}: нет записи симуляции создания", s.kind);
    }
    for r in &all {
        let name = format!("{} {}", r["id"], r["module"]);
        let c = scene(r, r["chain_id"].as_u64().unwrap()).await;
        let p = args::plan_as(&c, DEX, wallet(r)).unwrap_or_else(|e| panic!("{name}: {}", e.message));
        assert_eq!(json!(p.module), r["module"], "{name}");
        assert_eq!(p.data, r["input"].as_str().unwrap().parse::<Bytes>().unwrap(), "{name}: данные транзакции");
        let code: Bytes = r["code"].as_str().unwrap().parse().unwrap();
        assert_eq!(p.runtime_hash, keccak256(&code), "{name}: код в сети");
        println!("{name}: аргументы {:?}, газ создания {}, код {:#x}", p.args, r["gas_used"], p.runtime_hash);
    }
    // Две фабрики Clober — два модуля: код каждого привязан к своей фабрике.
    let clober: Vec<_> = all.iter().filter(|r| r["module"] == "CloberV1Module").collect();
    assert!(clober.len() == 2 && clober[0]["code"] != clober[1]["code"]);
}

#[tokio::test]
async fn foreign_network_and_missing_argument_are_refused_by_name() {
    for r in &records() {
        let chain = r["chain_id"].as_u64().unwrap();
        let away = args::plan_as(&scene(r, 56).await, DEX, wallet(r)).err().map(|e| (e.code, e.message));
        assert!(away.as_ref().is_some_and(|(c, m)| *c == ErrorCode::NotApplicable && m.contains("dex.evm_chain_id = 56")), "{away:?}");
        let spec = SPECS.iter().find(|s| r["kind"] == s.kind).unwrap();
        for (_, from) in spec.args.iter().chain(spec.fixed) {
            let c = scene(r, chain).await;
            let (name, scope) = match from {
                super::code::Source::Dex(n) => (*n, Scope::Dex(DEX.into())),
                super::code::Source::Venue(n) => (*n, Scope::Venue(c.place.id.into())),
                super::code::Source::Hook(_) => ("dex.launch_roles", Scope::Dex(DEX.into())),
                super::code::Source::Kind(_) => continue,
                super::code::Source::Wallet => {
                    let why = args::plan_as(&c, DEX, None).err().map(|e| e.message).unwrap_or_default();
                    assert!(why.contains("адрес кошелька размещения"), "{why}");
                    continue;
                }
            };
            set(&c, name, scope, None).await;
            let why = args::plan_as(&c, DEX, wallet(r)).err().map(|e| (e.code, e.message));
            assert!(why.as_ref().is_some_and(|(c, m)| *c == ErrorCode::NotConfigured && m.contains(name)), "{name}: {why:?}");
        }
    }
}

#[tokio::test]
async fn only_directory_addresses_and_the_confirmed_data_are_sent() {
    let all = records();
    let r = all.iter().find(|r| r["kind"] == "clober_v1_module").unwrap();
    let c = scene(r, 42161).await;
    let p = deploy::fresh(&c, DEX).unwrap_or_else(|e| panic!("{}", e.message));
    let req = |sha: &str, cap: Option<&str>| ModuleDeployReq { dex: DEX.into(), sha256: sha.into(), max_gas_price_wei: cap.map(Into::into) };
    assert_eq!(deploy::confirmed(&c, &p, &req(&p.sha256, Some("20000000"))).unwrap(), U256::from(20_000_000));
    let code = |r: ModuleDeployReq| deploy::confirmed(&c, &p, &r).err().map(|e| e.code);
    assert_eq!(code(req("00", Some("20000000"))), Some(ErrorCode::QuoteMismatch));
    for cap in [None, Some("0"), Some("много")] {
        assert_eq!(code(req(&p.sha256, cap)), Some(ErrorCode::NotApplicable), "{cap:?}");
    }
    let other = json!("0x000000000000000000000000000000000000dead");
    set(&c, "dex.factory", Scope::Dex(DEX.into()), Some(other.clone())).await;
    let why = args::plan(&c, DEX).err().map(|e| e.message).unwrap_or_default();
    assert!(why.contains("dex.factory") && why.contains("справочнике"), "{why}");
    let c = scene(r, 42161).await;
    set(&c, "dex.router", Scope::Dex(DEX.into()), Some(other)).await;
    let why = deploy::fresh(&c, DEX).err().map(|e| e.message).unwrap_or_default();
    assert!(why.contains("уже записан") && why.contains("dex.router"), "{why}");
}

/// Решения 704, 705: запись модуля переводит DEX, торгующую без него, на вид с шагом исполнителя; официальный роутер Ring
/// переходит в dex.quoter. Повторное размещение — отказ: модуль записан.
#[tokio::test]
async fn saved_module_switches_the_kind_and_keeps_the_official_router() {
    let (module, hash) = (Address::repeat_byte(0xad), B256::repeat_byte(0x11));
    for r in records().iter().filter(|r| r["kind"] == "ring_few_v5" || r["kind"] == "ethervista_v5") {
        let c = scene(r, 1).await;
        let ring = r["kind"] == "ring_few_v5";
        let router = c.dex_addr("dex.router", DEX).ok();
        assert_eq!(router.is_some(), ring);
        if ring {
            deploy::fresh(&c, DEX).unwrap_or_else(|e| panic!("официальный роутер — не модуль: {}", e.message));
        }
        deploy::save(&c, DEX, module, hash).await.unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(json!(c.dex_text("dex.kind", DEX).unwrap()), r["kind"]);
        assert_eq!(c.dex_addr("dex.router", DEX).unwrap(), module);
        assert_eq!(c.dex_list("dex.module_runtime_hashes", DEX).unwrap(), [format!("{hash:#x}")]);
        if let Some(router) = router {
            assert_eq!(c.dex_addr("dex.quoter", DEX).unwrap(), router);
            let why = deploy::fresh(&c, DEX).err().map(|e| e.message).unwrap_or_default();
            assert!(why.contains("уже записан"), "{why}");
        }
    }
}

/// Решение 707 (Н5): запись размещения оборвалась на любом шаге — размещение не отказано и повторная запись доводит до конца.
#[tokio::test]
async fn an_interrupted_save_is_continued() {
    let (module, hash) = (Address::repeat_byte(0xad), B256::repeat_byte(0x11));
    for r in records().iter().filter(|r| r["kind"] == "ring_few_v5" || r["kind"] == "ethervista_v5") {
        let ring = r["kind"] == "ring_few_v5";
        let official = scene(r, 1).await.dex_addr("dex.router", DEX).ok();
        let steps = [
            ("dex.quoter", official.map(|a| json!(a))),
            ("dex.module_runtime_hashes", Some(json!([hash]))),
            ("dex.kind", Some(r["kind"].clone())),
        ];
        for done in 0..=steps.len() {
            let c = scene(r, 1).await;
            for (name, v) in steps.iter().take(done).filter(|(_, v)| v.is_some()) {
                set(&c, name, Scope::Dex(DEX.into()), v.clone()).await;
            }
            if ring {
                deploy::fresh(&c, DEX).unwrap_or_else(|e| panic!("шаг {done}: {}", e.message));
            }
            deploy::save(&c, DEX, module, hash).await.unwrap_or_else(|e| panic!("шаг {done}: {}", e.message));
            assert_eq!(json!(c.dex_text("dex.kind", DEX).unwrap()), r["kind"], "шаг {done}");
            assert_eq!(c.dex_addr("dex.router", DEX).unwrap(), module, "шаг {done}");
            if ring {
                assert_eq!(c.dex_addr("dex.quoter", DEX).ok(), official, "шаг {done}: официальный роутер не потерян");
            }
        }
    }
}

/// Решение 707 (Н7): неизвестный исход взноса и возврата запрещает повтор и называет модуль.
#[test]
fn unknown_reserve_outcome_forbids_a_repeat() {
    let module = Address::repeat_byte(0xad);
    for (take, what) in [(false, "Взнос запаса"), (true, "Возврат запаса")] {
        let e = reserve::unknown(GatewayError::new(ErrorCode::OutcomeUnknown, None, "причина"), module, take);
        for part in ["причина", what, "не повторяйте", &format!("{module:#x}")] {
            assert!(e.message.contains(part), "нет «{part}»: {}", e.message);
        }
    }
}

/// Решение 707 (Н3): список «Первого запуска» — ровно виды, которые меняет размещение.
#[test]
fn advice_knows_every_kind_the_placement_changes() {
    let pairs: Vec<_> = SPECS.iter().filter_map(|s| s.before.map(|b| (b, s.kind))).collect();
    assert_eq!(pairs, crate::settings::advice::PLACED);
}

/// Решение 704: что уходит при взносе и возврате запаса; без суммы и больше запаса — отказ.
#[test]
fn reserve_call_is_the_amount_the_person_confirmed() {
    let req = |amount: &str, take: bool| ModuleReserveReq { dex: DEX.into(), amount_wei: amount.into(), take, max_gas_price_wei: None };
    let have = U256::from(20_000_000_000_000_000_u64);
    let (data, value) = reserve::call(&req("20000000000000000", false), U256::ZERO).unwrap();
    assert_eq!((&data[..], value), (&keccak256("fundReserve()")[..4], have));
    let (data, value) = reserve::call(&req("20000000000000000", true), have).unwrap();
    assert_eq!((&data[..4], U256::from_be_slice(&data[4..]), value), (&keccak256("withdrawReserve(uint256)")[..4], have, U256::ZERO));
    for bad in [req("0", false), req("много", false), req("20000000000000001", true)] {
        assert!(reserve::call(&bad, have).is_err(), "{bad:?}");
    }
}

/// Каждая сборка сверена по modules.sha256; лишний или недостающий аргумент — ошибка, а не другой код; список видов
/// интерфейса (lib/moduleDeploy.js) — тот же.
#[test]
fn builds_and_the_screen_list_match() {
    let screen = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/ui/src/lib/moduleDeploy.js"));
    let listed = screen.split_once("BOT_MODULES = [").unwrap().1.split_once(']').unwrap().0;
    assert_eq!(listed.matches('\'').count(), 2 * SPECS.len());
    for s in SPECS {
        assert!(listed.contains(&format!("'{}'", s.kind)), "{}: нет в интерфейсе", s.kind);
        let b = built(s.module).unwrap();
        let words: Vec<(&str, B256)> = s.args.iter().chain(s.fixed).map(|(n, _)| (*n, B256::repeat_byte(1))).collect();
        assert!(b.runtime(&words).is_ok(), "{}", s.module);
        assert!(b.runtime(&words[1..]).is_err(), "{}: недостающий аргумент", s.module);
        let more: Vec<_> = words.iter().copied().chain([("лишний", B256::ZERO)]).collect();
        assert!(b.runtime(&more).is_err(), "{}: лишний аргумент", s.module);
    }
    assert!(built("ArbExecutor").is_err());
}
