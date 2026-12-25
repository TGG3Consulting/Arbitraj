//! Файл: tests/ride_pair_cancel_680.rs
//! Что проверяет: решение 680 — когда две котировки точки докупки идут одновременно, а когда подряд:
//! 1) searching: «да» только у точки подбора кандидата при заданном пределе и свободном месте фона (О1 критики);
//! 2) настоящий ride_quote::sell_after: в подборе обе котировки начаты сразу; в финале, в ярусе сделки и без мест фона
//!    ahead начинается только после конца total. Итог везде один; при внешнем источнике и на бирже — подряд (allowed).
//!
//! Данные — записанные пулы CAKE (route_common); локальный узел держит ответ о разрешениях, чтобы total не кончился раньше
//! проверки. Отмена и места — tests/ride_pair_places_680.rs.
//! Места и счётчики котировок — общий статик процесса: отдельный бинарник, тесты по очереди (TURN).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{ride_680_common, route_common}, arb::core::{ride_pair, ride_quote}, arb::gateway::cpu_budget.

mod ride_680_common;
mod route_common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use arb::core::ride_pair::{allowed, searching};
use arb::core::ride_quote::sell_after;
use arb::core::size::Fail;
use arb::core::types::Direction;
use arb::gateway::calc_share::{self, Share};
use arb::gateway::cpu_budget::{self, Limits, Permit, Tier};
use arb::gateway::urgency::{self, Urgency};
use arb::gateway::{patience, quote_purpose, quote_stage};

use ride_680_common::{Places, as_point, d, dex_set, places, seen, stand};

/// Срок, за который место обязано освободиться или достаться.
const SOON: Duration = Duration::from_secs(5);
/// Время, за которое вторая котировка началась бы, если бы шла одновременно.
const QUIET: Duration = Duration::from_millis(300);

/// Тесты файла — по одному.
static TURN: Mutex<()> = Mutex::new(());

/// Ведёт тест на своём рантайме и закрывает его без ожидания потоков счёта: повисший счёт — упавший тест, а не прогон.
fn alone(work: impl Future<Output = ()> + Send + 'static) {
    let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let done = rt.block_on(async { tokio::time::timeout(Duration::from_secs(120), tokio::spawn(work)).await });
    rt.shutdown_background();
    done.expect("тест не уложился в две минуты").expect("тест упал");
}

/// Ждёт (не дольше SOON), пока условие станет верным. Возвращает: дождались ли.
async fn until(ok: impl Fn() -> bool) -> bool {
    let wait = async {
        while !ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(SOON, wait).await.is_ok()
}

fn limits((total, deal, calc): Places) -> Limits {
    let n = |x: u64| usize::try_from(x).unwrap();
    Limits { total: n(total), reserve_deal: n(deal), reserve_calc: n(calc) }
}

/// Занять `n` мест яруса сделки.
fn hold(at: Places, n: usize) -> Vec<Permit> {
    (0..n).map(|_| cpu_budget::try_acquire(limits(at), Tier::Deal).expect("место")).collect()
}

#[test]
fn searching_only_for_a_candidate_point_with_spare_places() {
    alone(async {
        // Фону доступно 10 − 2 − 4 = 4 места.
        let at = (10, 2, 4);
        let s = route_common::ctx().await.settings;
        let ask = || async { searching(&s) };
        assert!(!as_point(ask()).await, "cpu.threads_max не задана");
        places(&s, at).await;
        assert!(as_point(ask()).await, "точка подбора кандидата");
        assert!(!urgency::scope(Urgency::Trade, ask()).await, "без короба");
        let share = || Arc::new(Share::new(true, true));
        assert!(!calc_share::scope(share(), ask()).await, "класс не задан — фон");
        assert!(!urgency::scope(Urgency::Quote, calc_share::scope(share(), ask())).await, "живой экран");
        assert!(!as_point(cpu_budget::scope(Tier::Deal, ask())).await, "задача сделки");
        assert!(!as_point(cpu_budget::scope(Tier::Background, ask())).await, "фон");
        assert!(!as_point(quote_stage::final_scope(ask())).await, "финал");
        assert!(!as_point(patience::exec_scope(ask())).await, "исполнение");
        let mut held = hold(at, 4);
        assert!(!as_point(ask()).await, "места фона заняты");
        held.pop();
        assert!(as_point(ask()).await, "место фона освободилось");
        drop(held);
        assert_eq!(cpu_budget::used(), 0);
    });
}

/// Полных котировок DEX с запуска процесса.
fn started() -> u64 {
    quote_purpose::snapshot().iter().map(|(_, full, _)| full).sum()
}

/// Как звать sell_after.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Call {
    Search,
    Final,
    DealTier,
    NoPlaces,
}

/// sell_after при закрытом узле: total доходит до чтения разрешений и ждёт. Возвращает: сколько котировок начато к этому
/// мигу и итог после открытия узла.
async fn order(call: Call) -> (u64, Result<Value, Fail>) {
    // Фону доступно 12 − 2 − 2 = 8 мест, кандидату — 10.
    let at = (12, 2, 2);
    let st = Arc::new(stand(&format!("order-{call:?}"), "graph", at).await);
    let held = if call == Call::NoPlaces { hold(at, 8) } else { vec![] };
    // Цена газа — в памяти заранее: закрытый узел держит только чтение разрешений.
    st.p.gas.wei(&st.p.ctx, &st.p.heads).await.expect("цена газа");
    st.node.open(false);
    let (before, asked) = (started(), st.node.asked());
    let s = st.clone();
    let job = tokio::spawn(async move {
        let work = sell_after(&s.core, &s.dir, d("1000"), d("309.05"));
        match call {
            Call::Final => as_point(quote_stage::final_scope(work)).await,
            Call::DealTier => as_point(cpu_budget::scope(Tier::Deal, work)).await,
            _ => as_point(work).await,
        }
    });
    assert!(until(|| st.node.asked() > asked).await, "{call:?}: котировка не дошла до чтения разрешений");
    tokio::time::sleep(QUIET).await;
    let now = started() - before;
    assert!(!job.is_finished(), "{call:?}: котировка кончилась при закрытом узле");
    st.node.open(true);
    let out = tokio::time::timeout(Duration::from_secs(30), job).await.expect("sell_after висит").unwrap();
    assert_eq!(started() - before, 2, "{call:?}: котировок в точке всегда две");
    drop(held);
    assert!(until(|| cpu_budget::used() == 0).await, "{call:?}: место не отдано");
    (now, seen(&out))
}

#[test]
fn sell_after_starts_ahead_early_only_in_the_search() {
    alone(async {
        let (begun, want) = order(Call::Search).await;
        assert_eq!(begun, 2, "в подборе обе котировки идут сразу");
        assert!(want.is_ok(), "стенд не считает: {want:?}");
        for call in [Call::Final, Call::DealTier, Call::NoPlaces] {
            let (begun, got) = order(call).await;
            assert_eq!(begun, 1, "{call:?}: ahead начат до конца total");
            assert_eq!(got, want, "{call:?}");
        }
    });
}

#[test]
fn outside_source_or_exchange_keeps_the_sequence() {
    alone(async {
        let st = stand("allowed", "graph", (12, 2, 2)).await;
        let back = Direction { buy_on: st.dir.sell_on.clone(), sell_on: st.dir.buy_on.clone(), ..st.dir.clone() };
        assert!(as_point(allowed(&st.core, &st.dir)).await, "продажа на DEX без внешних источников");
        assert!(!as_point(allowed(&st.core, &back)).await, "продажа на бирже");
        assert!(!allowed(&st.core, &st.dir).await, "вне подбора");
        dex_set(&st.p, "pancakex.trading", json!(true)).await;
        assert!(!as_point(allowed(&st.core, &st.dir)).await, "PancakeSwap X ходит наружу на каждой котировке");
    });
}
