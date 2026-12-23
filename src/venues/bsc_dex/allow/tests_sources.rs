//! Решение 586 (критика, п. 2) — каждое место выдачи approve имеет источник получателя в «используется сейчас»
//! (allow/used.rs). Места берутся из самого кода: файлы venues/, где строится approve для отправки, и источники с
//! настройкой «X.trading» каталога; таблица tests_places.rs обязана совпасть с ними. Значения настроек — адреса из
//! config/first_run_dex.json, роутер Hashflow — config/hashflow_routers.json, роутер KyberSwap — записанный ответ API.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use alloy_primitives::Address;
use serde_json::{Value, json};

use super::pairs::{self, Coins};
use super::sources::{self, EXTERNAL, HASHFLOW, KYBER, SMART_INNER};
use super::spenders;
use super::tests_past::{OLD, a, profile, recorded, redeployed};
use super::tests_places::{APPROVE, Src, TRADING};
use super::used::Used;
use crate::gateway::allowances::AllowanceKind;
use crate::settings::catalog;
use crate::settings::scope::Scope;
use crate::venues::bsc_dex::ctx::Ctx;
use crate::venues::bsc_dex::pools::registry::Registry;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/venues/bsc_dex")
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Строит ли код approve: функции wallet/approve.rs, approve_executor.rs или сам вызов ERC-20.
fn grants(code: &str) -> bool {
    let calls = ["::fork_missing(", "::fork_all(", "::fork_exact(", "::fork_known(", "approve::all(", "approve::missing(",
        "approve::at_block(", "approve_executor::all(", "approve_executor::missing(", "approveCall {"];
    code.lines().filter(|l| !l.trim_start().starts_with("//")).any(|l| calls.iter().any(|c| l.contains(c)))
}

#[test]
fn every_place_that_grants_approval_is_in_the_table() {
    let mut all = Vec::new();
    files(&root().join("exec"), &mut all);
    files(&root().join("../kyberswap"), &mut all);
    // Папка источника — по файлу из таблицы: у нескольких источников она может быть общей.
    let dirs: BTreeSet<&str> = TRADING
        .iter()
        .flat_map(|(name, list)| list.iter().map(move |s| if let Src::Venue(_, f) = *s { f.split('/').next().unwrap_or(f) } else { *name }))
        .collect();
    for d in dirs {
        files(&root().join(d), &mut all);
    }
    let found: BTreeSet<String> = all
        .iter()
        .filter(|p| !p.to_string_lossy().contains("tests") && grants(&std::fs::read_to_string(p).unwrap()))
        .map(|p| p.strip_prefix(root()).unwrap().to_string_lossy().into_owned())
        .collect();
    let table: BTreeSet<String> = APPROVE.iter().map(|(f, _)| f.to_string()).collect();
    assert_eq!(found, table, "новое место approve — впишите источник получателя (tests_places.rs, allow/sources.rs)");
    let trading: BTreeSet<&str> = catalog::all().filter_map(|d| d.name.strip_suffix(".trading")).collect();
    assert_eq!(trading, TRADING.iter().map(|(n, _)| *n).collect(), "новый источник «X.trading»");
}

/// Каждая настройка таблицы: есть в каталоге, читается в названном файле — полным именем или через key("имя без
/// приставки источника").
fn named(name: &str, file: &str) {
    assert!(catalog::find(name).is_some(), "{name} нет в каталоге");
    let code = std::fs::read_to_string(root().join(file)).unwrap();
    let short = format!("key(\"{}\")", name.split_once('.').unwrap().1);
    assert!(code.contains(&format!("\"{name}\"")) || code.contains(&short), "{file} не читает {name}");
}

/// Роутер из записанного ответа API KyberSwap (tests/data/kyber_http_2026-11-28).
fn kyber_router() -> String {
    let raw = include_str!("../../../../tests/data/kyber_http_2026-11-28/base-kyber-quote-open.json");
    let at = raw.find("routerAddress").unwrap();
    raw[at..].split(|c: char| !c.is_ascii_alphanumeric()).find(|w| w.starts_with("0x") && w.len() == 42).unwrap().into()
}

async fn put(c: &Ctx, name: &str, scope: Scope, v: Value) {
    c.settings.set(name, scope, Some(v), "тест").await.unwrap();
}

#[tokio::test]
async fn every_source_is_in_use_now() {
    let (mut c, dir) = redeployed("sources").await;
    put(&c, "dex.evm_chain_id", Scope::Venue("bsc_dex".into()), json!(56)).await;
    c.evm_chain = Default::default();
    let reg = Registry::default();
    let hashflow: Value = serde_json::from_str(include_str!("../../../../config/hashflow_routers.json")).unwrap();
    let hashflow = a(hashflow["routers"]["56"].as_str().unwrap());
    let kyber = a(kyber_router().as_str());
    assert!(!Used::read(&c).unwrap().has(&reg, hashflow, None), "торговля Hashflow выключена");
    crate::venues::kyberswap::router_seen::note(kyber);
    assert!(!Used::read(&c).unwrap().has(&reg, kyber, None), "исполнение через KyberSwap выключено");
    put(&c, "hashflow.trading", Scope::Venue("bsc_dex".into()), json!(true)).await;
    put(&c, "exec.via_kyber", Scope::Venue("bsc_dex".into()), json!(true)).await;
    let used = Used::read(&c).unwrap();
    assert!(used.has(&reg, hashflow, None) && used.has(&reg, kyber, None));
    // На экране у обоих — откуда адрес; в список они попадают и без «Проверить адрес».
    assert_eq!(spenders::label(&c, hashflow).await.unwrap().as_deref(), Some(HASHFLOW));
    assert_eq!(spenders::label(&c, kyber).await.unwrap().as_deref(), Some(KYBER));
    let list = spenders::of_dex(&c, &[]).await.unwrap();
    assert!([hashflow, kyber].iter().all(|x| list[0].all && list[0].direct.iter().any(|s| s.addr == *x)));
    let addr = profile("uniswap_v2", "dex.router");
    let id = Scope::Dex("pancakeswap_v2".into());
    for (place, list) in APPROVE.iter().chain(TRADING) {
        for s in *list {
            match *s {
                // Любая настройка области «DEX» считается используемой: проверка — на настройке вида «адрес».
                Src::Dex(name, file) => named(name, file),
                Src::Venue(name, file) => {
                    named(name, file);
                    assert!(EXTERNAL.contains(&name) || name == SMART_INNER, "{place}: {name} нет в EXTERNAL");
                }
                Src::Executor => assert!(used.has(&reg, spenders::executors(&c).await.unwrap()[0].addr, None)),
                Src::Pool | Src::Hashflow | Src::Kyber => {}
            }
        }
    }
    assert!(!used.has(&reg, a(addr.as_str().unwrap()), None));
    put(&c, "dex.router", id, addr.clone()).await;
    assert!(Used::read(&c).unwrap().has(&reg, a(addr.as_str().unwrap()), None));
    // Строка «сеть роль адрес хеш»: берётся адрес, хеш — нет. Умный режим: Permit2 и роутер внутри него.
    let permit2 = profile("pancakeswap_ethereum", "dex.permit2");
    let ur = profile("pancakeswap_ethereum", "dex.universal_router");
    put(&c, "smart.permit2", Scope::Venue("bsc_dex".into()), permit2.clone()).await;
    put(&c, SMART_INNER, Scope::Venue("bsc_dex".into()), ur.clone()).await;
    let used = Used::read(&c).unwrap();
    assert!(used.has(&reg, a(ur.as_str().unwrap()), Some(a(permit2.as_str().unwrap()))));
    let d = spenders::of_dex(&c, &[]).await.unwrap();
    assert_eq!(d[0].inner.iter().map(|s| s.role.as_str()).collect::<Vec<_>>(), [SMART_INNER]);
    assert!(sources::outside(&c).iter().all(|(.., on)| *on));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn address_check_reads_every_coin_directly_and_inside_permit2() {
    let known: Vec<Address> = recorded().into_iter().map(|(t, _)| t).collect();
    let permit2 = a(profile("uniswap_v2", "dex.permit2").as_str().unwrap());
    let p = pairs::check(&Coins { spend: Vec::new(), known }, a(OLD), None, &[permit2]);
    assert_eq!(p.len(), 12, "шесть монет: напрямую и внутри Permit2");
    assert!(p.iter().all(|p| p.spender.addr == a(OLD) && p.spender.role == "введён вручную"));
    assert_eq!(p.iter().filter(|p| p.via == Some(permit2) && p.kind == AllowanceKind::Permit2).count(), 6);
}
