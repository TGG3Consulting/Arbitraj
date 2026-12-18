//! Файл: tests/dexdex_universe_ready.rs
//! Что делает: суды С-7-1 (Б1) и С-7-2 (Б3) review-7, этап 7 DEX ↔ DEX — «вселенная готова считать» (universe_ready.rs)
//! на записанных данных: пулы tests/data/routes_2026-10-29 (route_common), НАСТОЯЩИЙ владелец фонового графа вселенной
//! (pools/graph_owner.rs ensure), dex.graph_background = да — как на живом BSC после выкладки службы вселенной:
//! (1) не заданы dex_dex.enum_max_branches / enum_max_ms / money.max_per_trade_usd — не готова, причина названа;
//! (2) задана часть — не готова, причина — следующая недостающая настройка;
//! (3) Б3: всё задано, владелец запущен, снимка ещё нет (тест не уступал рантайм после ensure — current_thread, первая
//!     сборка не началась) — путь вселенной НЕ включается, котировка циклов прежняя (рыночный реестр, peer = None);
//! (4) владелец опубликовал снимок — путь вселенной (реестр вселенной с peer = рыночный реестр);
//! (4а) суд С-8-5 (П2-5): dex_dex.max_cycles_memory не задана или меньше dex_dex.max_cycles — не готова;
//! (4б) П2-2: замок памяти прохода занят — решение проверки балансов баз прежнее («не готова» с причиной и «готова»);
//! (5) Б3/Б4: копия вселенной на якоре CAKE (Tokens::anchored, без записи настройки и без await), снимок собран на
//!     USDT — прежний путь;
//! (5а) П2: снимок отстал больше dex.graph_max_lag_ms (настоящая запись пула в реестр вселенной, сон потока без
//!     уступки рантайма) — прежний путь; условие готовности = условие прохода (graph_read::current);
//! (6) запись в журнал — только на переходе «готова / не готова» (повтор того же решения — без записи).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, universe_link, universe_ready, pools::{graph,
//! graph_owner}}.

mod route_common;

use std::time::Duration;

use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{graph, graph_owner};
use arb::venues::bsc_dex::universe_link::live;
use arb::venues::bsc_dex::universe_ready::{changed, why_not};
use route_common::*;

/// Задать настройку площадки. Ошибок нет (паника теста — не записалась).
async fn set(p: &Parts, n: &str, v: serde_json::Value) {
    p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
}

/// Котировка циклов по вселенной (реестр вселенной с peer) или прежняя (рыночный реестр). Ошибок нет.
fn on_universe(p: &Parts) -> bool {
    p.cycle_quoting().reg.peer().is_some()
}

#[tokio::test]
async fn universe_path_only_when_ready_to_count() {
    let p = parts().await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    let u = p.universe();
    set(&p, "dex.graph_background", json!(true)).await;
    // (0) суд С-8-4: служба вселенной не работает — не готова первой причиной; дальше — как после начала её сеанса.
    let why = why_not(&p.ctx, &u).expect("служба не работает — вселенная не должна быть готова");
    assert!(why.contains("служба вселенной не работает"), "{why}");
    u.running.store(true, std::sync::atomic::Ordering::Release);
    // (1) ничего не задано — не готова, причина названа.
    let why = why_not(&p.ctx, &u).expect("без пределов перебора вселенная не должна быть готова");
    assert!(why.contains("dex_dex.enum_max_branches"), "{why}");
    // (2) часть — не готова, причина — следующая недостающая.
    set(&p, "dex_dex.enum_max_branches", json!(100_000)).await;
    set(&p, "dex_dex.enum_max_ms", json!(60_000)).await;
    let why = why_not(&p.ctx, &u).expect("без money.max_per_trade_usd вселенная не должна быть готова");
    assert!(why.contains("money.max_per_trade_usd"), "{why}");
    set(&p, "money.max_per_trade_usd", json!(100)).await;
    // (3) Б3: владелец запущен, снимка нет (до первого await после ensure задача владельца не выполнялась).
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    graph_owner::ensure(&p.ctx, &u.reg, &u.tokens, tx);
    assert!(u.reg.graph_cache().bg().started() && u.reg.graph_cache().bg().load().is_none());
    let why = why_not(&p.ctx, &u).expect("снимка нет — вселенная не должна быть готова");
    assert!(why.contains("снимка нет"), "{why}");
    assert!(!live(&p.ctx, &u) && !on_universe(&p), "снимка нет — путь вселенной включился, сигналы пропали бы");
    // (4) владелец опубликовал снимок — путь вселенной.
    let bg = u.reg.graph_cache().bg().clone();
    for _ in 0..1000 {
        if bg.load().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(bg.load().is_some(), "владелец не опубликовал снимок за 10 с");
    assert_eq!(why_not(&p.ctx, &u), None, "снимок на якоре USDT опубликован, а не готова");
    assert!(live(&p.ctx, &u) && on_universe(&p), "вселенная готова и снимок есть, а путь прежний");
    // (4а) суд С-8-5: dex_dex.max_cycles_memory не задана или меньше dex_dex.max_cycles — не готова (П2-5).
    set(&p, "dex_dex.max_cycle_len", json!(4)).await;
    set(&p, "dex_dex.max_cycles", json!(20)).await;
    let why = why_not(&p.ctx, &u).expect("без dex_dex.max_cycles_memory вселенная не должна быть готова");
    assert!(why.contains("dex_dex.max_cycles_memory"), "{why}");
    set(&p, "dex_dex.max_cycles_memory", json!(10)).await;
    assert!(why_not(&p.ctx, &u).is_some_and(|w| w.contains("dex_dex.max_cycles_memory")), "память меньше max_cycles — готова");
    set(&p, "dex_dex.max_cycles_memory", json!(200)).await;
    assert_eq!(why_not(&p.ctx, &u), None, "память задана, а не готова");
    // (4б) П2-2: замок памяти занят проходом — решение проверки балансов баз прежнее (и «не готова», и «готова»).
    u.scan.lock().await.held = Some((0, Err("откат balanceOf".into())));
    let why = why_not(&p.ctx, &u).expect("балансы не прочитаны — вселенная не должна быть готова");
    let mut busy = u.scan.lock().await;
    assert_eq!(why_not(&p.ctx, &u), Some(why), "замок занят — решение «не готова» не прежнее");
    busy.held = None;
    drop(busy);
    assert_eq!(why_not(&p.ctx, &u), None, "балансы прочитаны, а не готова");
    let busy = u.scan.lock().await;
    assert_eq!(why_not(&p.ctx, &u), None, "замок занят — решение «готова» не прежнее");
    drop(busy);
    // (5) Б4 (суд С-7-3): якорь другой — копия вселенной с токенами на якоре CAKE (без записи настройки и без await:
    // владелец не успевает пересобрать снимок); снимок собран на USDT — прежний путь.
    let mut u2 = u.clone();
    u2.tokens = u2.tokens.anchored(CAKE);
    let why = why_not(&p.ctx, &u2).expect("снимок на другом якоре — вселенная не должна быть готова");
    assert!(why.contains("другой расчётной монеты"), "{why}");
    assert!(!live(&p.ctx, &u2), "снимок на другом якоре — путь вселенной остался");
    // (5а) П2 (суд С-7-3): снимок отстал больше dex.graph_max_lag_ms — прежний путь (то же условие, что у прохода,
    // graph_read::current). Детерминированно: ждём снимок без догоняющей сборки; затем без await — настоящая запись
    // пула в реестр вселенной (отметка изменения, graph_changes.rs mark), блокирующий сон потока 20 мс (однопоточный
    // рантайм: владелец не забирает отметку) и проверка.
    set(&p, "dex.graph_max_lag_ms", json!(1)).await;
    for _ in 0..1000 {
        if bg.load().is_some() && !bg.catching_up() && bg.changes.lag().is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!bg.catching_up() && bg.changes.lag().is_none(), "владелец не закончил сборку за 10 с");
    assert_eq!(why_not(&p.ctx, &u), None, "снимок свежий, а не готова");
    let got = load("tests/data/routes_2026-10-29");
    u.reg.put(v2(&got, "WBNB-USDT v2", WBNB_USDT_V2, WBNB, USDT));
    std::thread::sleep(Duration::from_millis(20));
    let why = why_not(&p.ctx, &u).expect("снимок отстал — вселенная не должна быть готова");
    assert!(why.contains("отстал"), "{why}");
    assert!(!live(&p.ctx, &u) && !on_universe(&p), "снимок отстал — путь вселенной остался");
    // (6) переходы: первое решение и смена — запись; повтор — без записи.
    let v = "dexdex_universe_ready_test";
    assert!(changed(v, false), "первое решение — запись");
    assert!(!changed(v, false), "повтор «не готова» — без записи");
    assert!(changed(v, true), "переход в «готова» — запись");
    assert!(!changed(v, true), "повтор «готова» — без записи");
    assert!(changed(v, false), "переход в «не готова» — запись");
}
