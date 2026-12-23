//! Файл: venues/bsc_dex/quote/flash_busy_rec.rs
//! Что делает: решение 579, этап 4 (v7-1 критики) — кредитор займа, чьё хранилище зовёт шаг круга, по записям живой
//! симуляции tests/data/flash_busy_2026-12-23 (README там же): пул, шаг, книга кредиторов и ответ узла — из записи.
//! На каждое семейство — Balancer V2, Infinity CL (ERC-20), Bin (ERC-20), Stable, Balancer V3:
//! - запись: откат именно у хранилища (V2 BAL#400, Infinity LockerAlreadySet), Balancer V3 — круг прошёл;
//! - busy (flash_pick.rs) видит хранилище ровно там, где запись откатилась;
//! - сигнал, котировка и сделка (окружения как в flash_book_rec.rs, отбор proven.rs): пара «займ и обмен у одного
//!   хранилища» не выбирается даже единственной, займ у другого кредитора остаётся; Balancer V3 выбирается.
//!
//! Запись Infinity Stable не снималась: шаг тот же INF_CL и тот же Vault, что у записи CL; из неё и берётся книга, пул —
//! крючок из docs/notes/infinity-stable-2026-11-03.md. Состояние пулов правилу не нужно.
//! Кто вызывает: cargo test (модуль подключён в quote/flash_book.rs под cfg(test)).
//! От чего зависит: quote/{flash_pick, flash_book, flash_book_rec, route_calc}.rs, exec/flash/{proven, records_tests}.rs.
//! Настройки: dex.vault, dex.evm_chain_id (задаёт сам тест из записи).

use alloy_primitives::{Address, B256, U256, address, hex};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::super::super::ctx::Ctx;
use super::super::super::exec::flash::records_tests::file;
use super::super::super::exec::flash::{Lender, proven};
use super::super::super::pools::families;
use super::super::super::pools::key::{InfinityPoolKeyData, PoolKey};
use super::super::super::pools::registry::Entry;
use super::super::route_calc::Leg;
use super::super::select::Usable;
use super::super::flash_pick;
use super::Row;
use super::rec::{offer, version, wallet};
use crate::core::types::{Pool, PoolRef, PoolState, VenueId};
use crate::settings::scope::Scope;

const DIR: &str = "tests/data/flash_busy_2026-12-23";
const STABLE_HOOK: Address = address!("0x86c3DC08FB5a6663cCa15551575d5429e5Efc017");
const DEX: &str = "x-busy-579";

/// Что делает: слово № i данных шага. Ошибок нет (паника теста).
fn word(data: &[u8], i: usize) -> B256 {
    B256::from_slice(&data[i * 32..(i + 1) * 32])
}

/// Что делает: пул шага записи как запись реестра: ссылка и ключ — из данных шага. Ошибок нет (паника теста).
fn entry(kind: &str, data: &[u8], tin: Address, tout: Address) -> Entry {
    let family = families::make(DEX, kind).unwrap();
    let at = |i| Address::from_word(word(data, i));
    let (reference, key) = match kind {
        // id пула Balancer V2: первые 20 байт — адрес пула.
        "balancer_v2" => (PoolRef::Contract(Address::from_slice(&data[..20])), None),
        "balancer_v3" => (PoolRef::Contract(at(0)), None),
        _ => {
            let fee = U256::from_be_bytes(word(data, 4).0).to::<u32>();
            let mut k = InfinityPoolKeyData {
                currency0: at(0), currency1: at(1), hooks: at(2), manager: at(3), fee, parameters: word(data, 5),
            };
            let (manager, stable) = (k.manager, kind == "pancake_infinity_stable");
            if stable {
                k.hooks = STABLE_HOOK;
            }
            let key = PoolKey::Infinity(k);
            let id = key.id();
            (if stable { PoolRef::Contract(STABLE_HOOK) } else { PoolRef::Singleton { manager, id } }, Some(key))
        }
    };
    let pool = Pool {
        venue: VenueId("bsc_dex".into()),
        family: family.id.into(),
        kind: family.kind,
        reference,
        token0: tin.min(tout),
        token1: tin.max(tout),
        fee_pips: None,
        tick_spacing: None,
        bin_step: None,
        hooks: None,
        state: PoolState::V2 { reserve0: U256::ZERO, reserve1: U256::ZERO },
        block: 1,
        received_at: chrono::Utc::now(),
    };
    Entry {
        family,
        pool,
        ticker: "X".into(),
        coin: tout,
        usdt: tin,
        key,
        ticks: None,
        bins: None,
        synced_block: 1,
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    }
}

/// Что делает: проверка одного семейства (см. шапку). Принимает: каталог записи, вид DEX, текст отката хранилища (None —
/// по записи второй раз пускает). Ошибок нет (паника теста).
async fn family(tag: &str, kind: &str, locked: Option<&str>) {
    let dir = format!("{DIR}/{tag}");
    let (s, books) = (file(&dir, "summary.json"), file(&dir, "lenders.json"));
    let step: Vec<&str> = s["steps"][0].as_str().unwrap().split(':').collect();
    let adr = |i: usize| step[i].parse::<Address>().unwrap();
    let (vault, tin, tout) = (adr(1), adr(2), adr(3));
    let e = entry(kind, &hex::decode(step[5]).unwrap(), tin, tout);

    // Запись: у хранилища шага — откат с этим текстом или прошедший круг.
    let own = |c: &&Value| Lender::parse(c["lender"].as_str().unwrap()).unwrap().address == vault;
    let case = s["cases"].as_array().unwrap().iter().find(own).unwrap();
    assert_eq!(case["ok"], locked.is_none(), "{tag}");
    assert!(locked.is_none_or(|t| case["why"].as_str().unwrap().contains(t)), "{tag}: {}", case["why"]);

    let c: Ctx = crate::venues::bsc_dex::settings_epoch::tests::ctx("flash-busy").await;
    let set = async |n: &str, at: Scope, v: Value| c.settings.set(n, at, Some(v), "тест").await.unwrap();
    set("dex.evm_chain_id", Scope::Venue(c.place.id.into()), s["chain_id"].clone()).await;
    let usable = Usable {
        one_share_only: false,
        gas: 0,
        hook_pct: Decimal::ZERO,
        tax_pct: Decimal::ZERO,
        hook: Default::default(),
    };
    let legs = [Leg { entry: e, usable, token_in: tin, token_out: tout, dec_in: 18, dec_out: 18 }];
    assert!(!flash_pick::busy(&c, &legs).contains(&vault), "{tag}: без dex.vault адреса взять неоткуда");
    set("dex.vault", Scope::Dex(DEX.into()), json!(format!("{vault:#x}"))).await;
    let busy = flash_pick::busy(&c, &legs);
    assert_eq!(busy.contains(&vault), locked.is_some(), "{tag}: {busy:?}");

    let token: Address = books["token"].as_str().unwrap().parse().unwrap();
    let list = books["books"].as_array().unwrap();
    let lender = |b: &Value| Lender::parse(b["lender"].as_str().unwrap()).unwrap();
    let rows: Vec<Row> = list.iter().map(|b| (lender(b), offer(&lender(b), token, b))).collect();
    let amount: U256 = s["amount"].as_str().unwrap().parse().unwrap();
    wallet(&c).await;
    version(&c, s["executor_version"].as_str().unwrap()).await;
    let (sig, w) = (c.clone(), c.with_account("w1"));
    for (who, ctx, live) in [("сигнал", &sig, false), ("котировка", &w, false), ("сделка", &w, true)] {
        let mut now = rows.clone();
        proven::mark(ctx, &mut now, live);
        let busy = flash_pick::busy(ctx, &legs);
        // Займ у другого кредитора остаётся.
        let other = flash_pick::pick(&now, amount, &busy, &[]).unwrap_or_else(|e| panic!("{tag}, {who}: {e}"));
        assert!(locked.is_none() || other.lender.address != vault, "{tag}, {who}");
        // Кроме хранилища шага никого не осталось: исключено — займа нет; Balancer V3 — займ у него.
        let rest: Vec<Lender> = now.iter().map(|(l, _)| *l).filter(|l| l.address != vault).collect();
        match (flash_pick::pick(&now, amount, &busy, &rest), locked) {
            (Ok(p), None) => assert_eq!(p.lender.address, vault, "{tag}, {who}"),
            (Err(w), Some(_)) => assert!(w.contains("его контракт вызывает шаг цикла"), "{tag}, {who}: {w}"),
            (r, _) => panic!("{tag}, {who}: {r:?}"),
        }
    }
}

#[tokio::test]
async fn balancer_v2_vault_is_out() {
    family("ethereum_balancer_v2_v5", "balancer_v2", Some("BAL#400")).await;
}

#[tokio::test]
async fn infinity_erc20_and_stable_vault_is_out() {
    let locked = Some("0xc6742a3f"); // LockerAlreadySet(address)
    family("bsc_inf_cl_v7", "pancakeswap_infinity_cl", locked).await;
    family("bsc_inf_bin_v7", "pancakeswap_infinity_bin", locked).await;
    family("bsc_inf_cl_v7", "pancake_infinity_stable", locked).await;
}

#[tokio::test]
async fn balancer_v3_vault_stays() {
    family("base_balancer_v3_v5", "balancer_v3", None).await;
}

/// Сигнал, котировка и сделка берут занятых из одного места — flash_pick::busy.
#[test]
fn three_places_share_busy() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/venues/bsc_dex");
    for f in ["quote/cycle_bases.rs", "quote/cycle_loan.rs", "exec/cycle_flash.rs"] {
        assert!(std::fs::read_to_string(root.join(f)).unwrap().contains("flash_pick::busy(ctx, "), "{f}");
    }
}
