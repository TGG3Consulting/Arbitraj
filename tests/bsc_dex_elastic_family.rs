//! Файл: tests/bsc_dex_elastic_family.rs
//! Что делает: подключение семейства KyberSwap Elastic (решение 81) без сети — таблица сопоставления (dex.kind =
//! kyber_elastic; решение 121 B2 — только сигнал, не исполним), набор обязательных настроек (фабрика/роутер/квотер/
//! читатель тиков, длина части тиков — решение 475, БЕЗ Universal Router и Permit2 — форк), и заглушка сверки котировки с квотером на реальной записи (пока записи нет — #[ignore]).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::pools::families, arb::settings (настоящая SQLite во временной папке).
//! Математика Elastic на официальных значениях — tests/bsc_dex_elastic_math.rs (81a).

use std::collections::BTreeMap;

use alloy::sol_types::SolCall;
use alloy_primitives::U256;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::math::swap_elastic::{self, ElasticState};
use arb::venues::bsc_dex::node::abi_dex::IElasticQuoterV2;
use arb::venues::bsc_dex::pools::abi_elastic::IElasticPool;
use arb::venues::bsc_dex::pools::families::{self, Proto};
use arb::venues::bsc_dex::pools::ticks::{TickData, TickMap};

/// Окружение на настоящей SQLite без настроек.
async fn ctx(tag: &str) -> Ctx {
    let d = std::env::temp_dir().join(format!("arb-elastic-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    {
        let c = Ctx {
            raw: RawLog::start(d.join("raw"), settings.clone()),
            pace: Default::default(),
            failover: Default::default(),
            evm_chain: Default::default(),
            service: None,
            urgent: Default::default(),
            convert: false,
            universe: false,
            place: arb::venues::bsc_dex::ctx::Place::BSC,
            chains: Default::default(),
            account: None,
            index: Default::default(),
            settings,
            vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
            http: reqwest::Client::new(),
            journal,
        };
        // Решение 416: тикер газа площадки DEX — настройка (dex.gas_ticker).
        c.settings
            .set(
                "dex.gas_ticker",
                arb::settings::scope::Scope::Venue("bsc_dex".into()),
                Some(serde_json::json!("BNB")),
                "тест",
            )
            .await
            .unwrap();
        c
    }
}

async fn set(c: &Ctx, list: &[(&str, Scope, Value)]) {
    for (n, s, v) in list {
        c.settings
            .set(n, s.clone(), Some(v.clone()), "тест")
            .await
            .unwrap();
    }
}

/// kyber_elastic: в графе, но НЕ исполним (решение 121 B2: graphable, tradable=false, fork — своего пути через роутер
/// Elastic нет, только сигнал), требует фабрику/роутер/квотер/читатель тиков и НЕ требует Universal Router/Permit2.
#[tokio::test]
async fn elastic_family_requirements() {
    let c = ctx("req").await;
    let id = "kyberswap-elastic-bsc";
    let s = Scope::Dex(id.into());
    let a = json!("0x1111111111111111111111111111111111111111");

    // Один вид — ещё не подключён (нет остальных настроек).
    set(&c, &[("dex.kind", s.clone(), json!("kyber_elastic"))]).await;
    assert!(
        families::classify(&c, id)
            .unwrap_err()
            .contains("не задана dex.pool_enabled"),
        "{}",
        families::classify(&c, id).unwrap_err()
    );

    let f = families::make(id, "kyber_elastic").unwrap();
    assert_eq!(f.proto, Proto::KyberElastic);
    assert_eq!((f.graphable, f.tradable, f.fork), (true, false, true));

    // Обязательные настройки: фабрика, роутер, квотер, читатель тиков — и ни UR, ни Permit2.
    let req = families::required(&c, f);
    for name in [
        "dex.factory",
        "dex.router",
        "dex.quoter",
        "dex.tick_reader",
        "dex.elastic_ticks_chunk",
    ] {
        assert!(req.contains(&name), "нет {name} в required(): {req:?}");
    }
    for name in [
        "dex.universal_router",
        "dex.universal_router_version",
        "dex.permit2",
    ] {
        assert!(
            !req.contains(&name),
            "{name} не нужен форку Elastic: {req:?}"
        );
    }

    // Заданы все обязательные — подключена.
    set(
        &c,
        &[
            ("dex.pool_enabled", s.clone(), json!(true)),
            ("dex.factory", s.clone(), a.clone()),
            ("dex.router", s.clone(), a.clone()),
            ("dex.quoter", s.clone(), a.clone()),
            ("dex.tick_reader", s.clone(), a.clone()),
        ],
    )
    .await;
    // Решение 475: без длины части чтения тиков (dex.elastic_ticks_chunk) DEX не подключается.
    assert!(
        families::classify(&c, id)
            .unwrap_err()
            .contains("не задана dex.elastic_ticks_chunk"),
        "{}",
        families::classify(&c, id).unwrap_err()
    );
    set(&c, &[("dex.elastic_ticks_chunk", s.clone(), json!(1000))]).await;
    let f = families::classify(&c, id).unwrap();
    assert_eq!((f.graphable, f.tradable, f.fork), (true, false, true));
}

/// Ответ {"ok": "0x…"} записи → значение вызова ABI бота; None — откат.
fn ret<C: SolCall>(v: &Value) -> Option<C::Return> {
    let b = alloy_primitives::hex::decode(v["ok"].as_str()?).expect("hex");
    Some(C::abi_decode_returns(&b).expect("ABI бота"))
}

/// Расчёт Elastic v2 (math/swap_elastic) = QuoterV2.quoteExactInputSingle того же блока на записи публичного узла BSC
/// (tools/public_record/bsc_families.py elastic): состояние и тики — ABI бота (abi_elastic, load_elastic parse_ticks). Вход
/// больше, чем у пула есть на выход, квотер откатывает (перевод из пула) — такие строки не сверяются.
#[test]
fn elastic_quote_matches_quoter() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("elastic_")))
        .collect();
    dirs.sort();
    let file = std::fs::File::open(dirs.pop().expect("запись").join("responses.json.gz")).unwrap();
    let rec: Value = serde_json::from_reader(flate2::read::GzDecoder::new(file)).unwrap();
    let mut checked = 0;
    for p in rec["pools"].as_array().unwrap() {
        let st = ret::<IElasticPool::getPoolStateCall>(&p["getPoolState"]).unwrap();
        let liq = ret::<IElasticPool::getLiquidityStateCall>(&p["getLiquidityState"]).unwrap();
        let mut map = BTreeMap::new();
        for (t, raw) in p["ticks"].as_object().unwrap() {
            let i = ret::<IElasticPool::ticksCall>(raw).unwrap();
            if i.liquidityGross > 0 {
                map.insert(t.parse::<i32>().unwrap(), TickData { gross: i.liquidityGross, net: i.liquidityNet });
            }
        }
        let spacing = ret::<IElasticPool::tickDistanceCall>(&p["tickDistance"]).unwrap().as_i32();
        let ticks = TickMap { spacing, ticks: map.into(), words: (i16::MIN, i16::MAX) };
        let state = ElasticState {
            sqrt_p: U256::from(st.sqrtP),
            current_tick: st.currentTick.as_i32(),
            base_l: liq.baseL,
            reinvest_l: liq.reinvestL,
            fee_units: ret::<IElasticPool::swapFeeUnitsCall>(&p["swapFeeUnits"]).unwrap().to(),
            ticks: &ticks,
            v1: false,
        };
        let token0 = p["token0"]["ok"].as_str().unwrap()[26..].to_lowercase();
        for q in p["quotes"].as_array().unwrap() {
            let Some(want) = ret::<IElasticQuoterV2::quoteExactInputSingleCall>(q) else { continue };
            let zero = q["tokenIn"].as_str().unwrap().to_lowercase().ends_with(&token0);
            let amount: U256 = q["amountIn"].as_str().unwrap().parse().unwrap();
            let ours = swap_elastic::swap(&state, zero, true, amount).unwrap();
            assert_eq!((ours.amount_in, ours.amount_out), (want.usedAmount, want.returnedAmount), "{} {amount}", p["pool"]);
            checked += 1;
        }
    }
    assert!(checked > 0, "ни одного ответа квотера");
}
