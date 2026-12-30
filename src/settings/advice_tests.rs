//! Решение 604 — «Первый запуск»: заданное сейчас рядом с советом. Настоящие каталог, config/first_run.toml и
//! config/first_run_dex.json, настоящее хранилище (SQLite во временной папке).
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::*;
use crate::settings::recommendations::{Rec, parsed};
use crate::storage::{db::Db, journal::Journal};

async fn store(tag: &str) -> (Store, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("arb-advice-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let s = Store::load(db.clone(), changes, Journal::new(db, jtx)).await.unwrap();
    (s, dir)
}

/// Строки профиля DEX в области «id@сеть», как их строит api/first_run_dex.rs sections (списки — через запятую).
fn profile(id: &str) -> Vec<Rec> {
    let all: Vec<Value> = serde_json::from_str(include_str!("../../config/first_run_dex.json")).unwrap();
    let p = all.iter().find(|p| p["id"] == id).unwrap();
    let scope = format!("{id}@{}", p["network"].as_str().unwrap());
    let text = |v: &Value| match v {
        Value::Array(a) => a.iter().map(|x| x.as_str().unwrap()).collect::<Vec<_>>().join(", "),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let row = |(name, v): (&String, &Value)| Rec {
        name: name.clone(),
        value: Some(text(v)),
        prefill: Some(Prefill { kind: "Dex".into(), id: Some(scope.clone()) }),
        ..Default::default()
    };
    p["settings"].as_object().unwrap().iter().map(row).collect()
}

fn one(s: &Store, rec: Vec<Rec>) -> Vec<Rec> {
    let mut v = [Section { title: String::new(), intro: String::new(), rec }];
    fill(s, &mut v);
    let [x] = v;
    x.rec
}

fn by<'a>(rows: &'a [Rec], name: &str) -> &'a Rec {
    rows.iter().find(|r| r.name == name).unwrap()
}

#[tokio::test]
async fn changed_advice_for_thirdfy_kind_is_visible() {
    let (s, dir) = store("thirdfy").await;
    let dex = Scope::Dex("thirdfy@base".into());
    let set = |name: &'static str, scope: Scope, v: Value| {
        let s = s.clone();
        async move { s.set(name, scope, Some(v), "тест").await.unwrap() }
    };
    let rows = one(&s, profile("thirdfy"));
    assert!(rows.iter().all(|r| r.current.is_none() && r.diff.is_none()), "ничего не задано");
    set("dex.kind", dex.clone(), json!("algebra_integral")).await;
    let factory = by(&rows, "dex.factory").value.clone().unwrap();
    set("dex.factory", dex.clone(), json!(factory.parse::<alloy_primitives::Address>().unwrap().to_checksum(None))).await;
    set("dex.quoter_virtual", dex, json!(true)).await;
    // Соседняя область — не эта: значение оттуда не подставляется.
    set("dex.plugin_factory", Scope::Dex("thirdfy".into()), json!(factory)).await;
    let rows = one(&s, profile("thirdfy"));
    let kind = by(&rows, "dex.kind");
    assert_eq!((kind.current.as_deref(), kind.diff), (Some("algebra_integral"), Some(Diff::Value)));
    let f = by(&rows, "dex.factory");
    assert!(f.current.is_some() && f.current != f.value && f.diff.is_none(), "регистр адреса — не отличие");
    let q = by(&rows, "dex.quoter_virtual");
    assert_eq!((q.current.as_deref(), q.diff), (Some("да"), None));
    assert_eq!(by(&rows, "dex.plugin_factory").current, None);
    let _ = std::fs::remove_dir_all(dir);
}

/// Решение 770: у биржи был список валют — основную валюту изменить нельзя, «Заполнить отличающиеся» её не зовёт.
#[tokio::test]
async fn frozen_currency_is_not_a_difference() {
    let (s, dir) = store("frozen").await;
    let mexc = Scope::Venue("mexc".into());
    let shown = || {
        let prefill = Some(Prefill { kind: "Venue".into(), id: Some("mexc".into()) });
        let row = Rec { name: "venue.quote_asset".into(), value: Some("USDT".into()), prefill, ..Default::default() };
        let rows = one(&s, vec![row]);
        (rows[0].current.clone(), rows[0].diff)
    };
    s.set("venue.quote_asset", mexc.clone(), Some(json!("USDC")), "тест").await.unwrap();
    assert_eq!(shown(), (Some("USDC".into()), Some(Diff::Value)));
    s.set("venue.quote_list", mexc, Some(json!(["USDC", "USDT"])), "тест").await.unwrap();
    assert_eq!(shown(), (Some("USDC".into()), None));
    let _ = std::fs::remove_dir_all(dir);
}

/// Решение 707 (Н3): модуль размещён — вид и dex.router не зовут «Заполнить отличающиеся»; другое отличие видно, до размещения — тоже.
#[tokio::test]
async fn placed_module_is_not_a_difference() {
    let (s, dir) = store("module").await;
    let dex = Scope::Dex("ring-exchange-ethereum@ethereum".into());
    let module = json!("0x00000000000000000000000000000000000000ad");
    for (name, v) in [("dex.router", module), ("dex.few_factory", json!("0x00000000000000000000000000000000000000fe"))] {
        s.set(name, dex.clone(), Some(v), "тест").await.unwrap();
    }
    for (kind, router) in [("ring_few_v2", Some(Diff::Value)), ("ring_few_v5", None)] {
        s.set("dex.kind", dex.clone(), Some(json!(kind)), "тест").await.unwrap();
        let rows = one(&s, profile("ring-exchange-ethereum"));
        assert_eq!((by(&rows, "dex.kind").diff, by(&rows, "dex.router").diff), (None, router), "{kind}");
        assert_eq!(by(&rows, "dex.few_factory").diff, Some(Diff::Value), "{kind}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn comparison_is_by_kind_not_by_text() {
    let venue = Scope::Venue("bsc_dex".into());
    let d = |name: &str, scope: &Scope, now: Value, advice: &str| diff(catalog::find(name).unwrap(), scope, &now, advice);
    assert_eq!(d("profit.closure_share", &venue, json!("0.390"), "0.39"), None);
    assert_eq!(d("profit.closure_share", &venue, json!("0.4"), "0.39"), Some(Diff::Value));
    assert_eq!(d("venue.rest_url", &Scope::Venue("bybit".into()), json!("https://api.bybit.com/"), "https://api.bybit.com"), None);
    let ladder = "100, 200, 500, 1000, 2000, 5000, 10000";
    assert_eq!(d("uncapped.ladder_usdt", &Scope::Global, json!(["100", "200", "500", "1000", "2000", "5000", "10000"]), ladder), None);
    assert_eq!(d("uncapped.ladder_usdt", &Scope::Global, json!(["100"]), ladder), Some(Diff::Value));
    let base = "0x55d398326f99059fF775485246999027B3197955,0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c";
    let (usdt, wbnb) = base.split_once(',').unwrap();
    let list = |a: &str, b: &str| json!([a.to_lowercase().replace("0X", "0x"), b]);
    assert_eq!(d("dex_dex.base_tokens", &venue, list(usdt, wbnb), base), None);
    assert_eq!(d("dex_dex.base_tokens", &venue, list(wbnb, usdt), base), Some(Diff::Order), "порядок виден отдельно");
}

/// Свой узел с ключом в пути, параметрах или логине: на экран — только схема и хост; адрес из совета — целиком.
#[tokio::test]
async fn own_node_url_is_shown_without_key() {
    let (s, dir) = store("url").await;
    let toml = parsed().as_ref().unwrap();
    let row = toml.section.iter().flat_map(|x| x.rec.iter()).find(|r| r.name == "bsc.node_ws_url" && r.prefill.is_some()).unwrap();
    let scope = scope_of(row.prefill.as_ref().unwrap()).unwrap();
    let mut now = Vec::new();
    for v in ["wss://bsc.example.org:8443/v2/SECRET", "wss://bsc.example.org/?key=SECRET", "wss://SECRET@bsc.example.org", "wss://bsc.example.org", row.value.as_deref().unwrap()] {
        s.set("bsc.node_ws_url", scope.clone(), Some(json!(v)), "тест").await.unwrap();
        now.push(one(&s, vec![row.clone()]).remove(0).current.unwrap());
    }
    assert!(now.iter().all(|x| !x.contains("SECRET")), "{now:?}");
    assert!(now[0].starts_with("wss://bsc.example.org:8443/…"), "{}", now[0]);
    assert_eq!(now[3], "wss://bsc.example.org");
    assert_eq!(Some(&now[4]), row.value.as_ref(), "публичный адрес из совета — целиком");
    assert_eq!(host("1 graphql"), "1 graphql");
    let _ = std::fs::remove_dir_all(dir);
}

/// Каждый совет обеих таблиц: разбирается как значение своей настройки и сам от себя не отличается.
#[test]
fn every_advice_equals_itself() {
    let toml = parsed().as_ref().unwrap();
    let dex: Vec<Value> = serde_json::from_str(include_str!("../../config/first_run_dex.json")).unwrap();
    let dex = dex.iter().flat_map(|p| profile(p["id"].as_str().unwrap()));
    let mut seen = 0;
    for r in toml.section.iter().flat_map(|s| s.rec.iter().cloned()).chain(dex) {
        let (Some(text), Some(scope)) = (r.value.as_deref(), r.prefill.as_ref().and_then(scope_of)) else {
            continue;
        };
        let Some(def) = catalog::find(&r.name) else {
            continue;
        };
        let v = parse(def.kind, text);
        let kept = value::validate(def, &scope, &v).unwrap_or_else(|e| panic!("{} = {text}: {e}", r.name));
        assert_eq!(diff(def, &scope, &kept, text), None, "{} = {text}", r.name);
        seen += 1;
    }
    assert!(seen > 2000, "{seen}");
}

/// Таблица первого запуска: каждое имя есть в каталоге; лимиты от капитала (money.*; risk.* в деньгах и процентах) форма
/// не предзаполняет — их подбирает владелец, а число у risk.* остаётся советом. Из risk.* — только времена и штуки.
#[test]
fn table_names_exist_and_capital_limits_are_not_prefilled() {
    let toml = parsed().as_ref().unwrap();
    let mut times = 0;
    for r in toml.section.iter().flat_map(|s| s.rec.iter()) {
        let def = catalog::find(&r.name).unwrap_or_else(|| panic!("{} нет в каталоге", r.name));
        if hidden(&r.name) && r.prefill.is_some() {
            assert!(r.name.starts_with("risk.") && ["секунды", "штук"].contains(&def.unit), "{} — {}", r.name, def.unit);
            times += 1;
        }
    }
    assert_eq!(times, 4, "времена risk.* предзаполняются");
    let value = |name: &str| by(&toml.section.iter().flat_map(|s| s.rec.clone()).collect::<Vec<_>>(), name).value.clone();
    assert_eq!(value("risk.max_daily_loss_usd").as_deref(), Some("15"));
    assert_eq!(value("risk.drawdown_pct").as_deref(), Some("5"));
    assert_eq!(value("risk.drawdown_max_usd").as_deref(), Some("30"));
}

#[tokio::test]
async fn money_and_risk_are_hidden() {
    let (s, dir) = store("risk").await;
    let toml = parsed().as_ref().unwrap();
    let rec: Vec<Rec> = toml.section.iter().flat_map(|x| x.rec.iter().cloned()).collect();
    let risk = rec.iter().find(|r| r.name == "risk.auto_resume_check_s" && r.prefill.is_some()).unwrap().clone();
    let scope = scope_of(risk.prefill.as_ref().unwrap()).unwrap();
    s.set("risk.auto_resume_check_s", scope, Some(json!(7)), "тест").await.unwrap();
    let rows = one(&s, rec);
    for r in &rows {
        if hidden(&r.name) {
            assert!(r.current.is_none() && r.diff.is_none(), "{}", r.name);
            assert_eq!(r.hidden, r.value.is_some() && r.prefill.is_some(), "{}", r.name);
        }
    }
    let out = serde_json::to_value(by(&rows, "risk.auto_resume_check_s")).unwrap();
    assert!(out.get("current").is_none() && out.get("diff").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// Решение 733: у настроек релиза 638–670 есть строка «Первого запуска» — с числом или с методом. Числа отправки и займа
/// предзаполняются только площадке Ethereum: у других сетей они не мерены.
#[test]
fn release_1227_settings_have_advice() {
    let toml = parsed().as_ref().unwrap();
    let rows: Vec<&Rec> = toml.section.iter().flat_map(|s| s.rec.iter()).collect();
    let eth = |name: &str| {
        let r = rows.iter().find(|r| r.name == name && r.prefill.as_ref().is_some_and(|p| p.id.as_deref() == Some("eth_dex")));
        r.unwrap_or_else(|| panic!("нет совета {name}")).value.clone()
    };
    for (name, value) in [
        ("dex_dex.loan_max_usd", "1000000"),
        ("dex_dex.rate_lost_s", "60"),
        ("dex_dex.rate_step_pct", "1"),
        ("dex_dex.asleep_recheck_s", "3600"),
        ("send.private_miss_max", "3"),
        ("send.private_miss_pause_s", "900"),
        ("send.sell_tip_gwei", "0.2"),
        ("send.sell_target_blocks", "1"),
        ("send.sell_misses_max", "3"),
        ("send.sell_miss_notice_blocks", "5"),
        ("send.sell_wait_notice_s", "300"),
        ("send.tip_matrix_enabled", "да"),
    ] {
        assert_eq!(eth(name).as_deref(), Some(value), "{name}");
    }
    let method = |name: &str| rows.iter().any(|r| r.name == name && r.value.is_none() && r.method.is_some() && r.prefill.is_none());
    for name in ["dex_dex.calc_threads_max", "send.tip_matrix", "risk.max_daily_loss_total_usd"] {
        assert!(method(name), "{name} — строка с методом, без готового числа");
    }
    let threads = rows.iter().find(|r| r.name == "dex_dex.runtime_threads").expect("dex_dex.runtime_threads");
    assert_eq!((threads.value.as_deref(), threads.prefill.as_ref().map(|p| p.kind.as_str())), (Some("4"), Some("Global")));
}
