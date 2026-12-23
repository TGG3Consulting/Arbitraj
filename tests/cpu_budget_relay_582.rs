//! Файл: tests/cpu_budget_relay_582.rs
//! Что делает: решение 582, тест T4 — места потоков счёта (gateway/cpu_budget.rs, cpu_budget_wake.rs) не теряют
//! пробуждений. G1: освобождение разбудило ждущего Calc, а он ушёл по сроку, не взяв места, — место берёт ждущий фон
//! (до 582 пробуждение оставалось разрешением яруса Calc, фон спал). G2: два освобождения при одном ждущем Calc —
//! второе место достаётся фону. G3: пределы подняли на лету (новый вызов с большими числами) — ждущий фон берёт место
//! по новым пределам (до 582 ожидание держало пределы входа). Везде фон получает место быстрее 100 мс.
//! До 582 — по коду 2eb9826af (cpu_budget.rs:102-123, 207-221); прогоном на 2eb9826af не проверено. Отдельный бинарник:
//! места — общий статик процесса; фазы идут по очереди в одном тесте. Проверено только тестами.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::gateway::cpu_budget (настоящие места, без моков), tokio.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use arb::gateway::cpu_budget::{self, Limits, Permit, Tier, acquire, try_acquire};

/// Срок, за который фон обязан получить место.
const FAST: Duration = Duration::from_millis(100);

/// Пределы без резервов.
fn lim(total: usize) -> Limits {
    Limits { total, reserve_deal: 0, reserve_calc: 0 }
}

/// Ожидание места, которое тест опрашивает сам.
type Wait = Pin<Box<dyn Future<Output = Permit> + Send>>;

/// Один-два опроса ожидания (оно встаёт в ждущие и подписывается). Возвращает: место, если взяло сразу.
async fn poll_once(f: &mut Wait) -> Option<Permit> {
    tokio::select! {
        biased;
        p = f => Some(p),
        _ = tokio::task::yield_now() => None,
    }
}

/// Дождаться, пока число ждущих по ярусам станет `want` (задачи успели встать в ожидание).
async fn until_waiting(want: [usize; 3]) {
    for _ in 0..1_000 {
        if cpu_budget::snapshot().waiting == want {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("ждущих {:?}, ждали {want:?}", cpu_budget::snapshot().waiting);
}

/// Фон получает место быстрее FAST. Принимает: задачу фона.
async fn bg_gets(bg: tokio::task::JoinHandle<Permit>, case: &str) -> Permit {
    match tokio::time::timeout(FAST, bg).await {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => panic!("{case}: задача фона упала: {e}"),
        Err(_) => panic!("{case}: фон не получил место за {FAST:?} — пробуждение потеряно"),
    }
}

#[tokio::test]
async fn wakeups_are_not_lost_g1_g2_g3() {
    // G1: разбуженный Calc ушёл по сроку — место фону.
    let one = lim(1);
    let held = try_acquire(one, Tier::Calc).expect("первое место");
    let mut calc: Wait = Box::pin(acquire(one, Tier::Calc));
    assert!(poll_once(&mut calc).await.is_none(), "G1: Calc не должен взять занятое место");
    let bg = tokio::spawn(acquire(one, Tier::Background));
    until_waiting([0, 1, 1]).await;
    drop(held);
    drop(calc);
    let p = bg_gets(bg, "G1").await;
    drop(p);
    assert_eq!(cpu_budget::used(), 0, "G1: места не освобождены");

    // G2: два освобождения при одном ждущем Calc — второе место фону.
    let two = lim(2);
    let a = try_acquire(two, Tier::Calc).expect("место 1");
    let b = try_acquire(two, Tier::Calc).expect("место 2");
    let mut calc: Wait = Box::pin(acquire(two, Tier::Calc));
    assert!(poll_once(&mut calc).await.is_none(), "G2: мест нет");
    let bg = tokio::spawn(acquire(two, Tier::Background));
    until_waiting([0, 1, 1]).await;
    drop(a);
    drop(b);
    let c = tokio::time::timeout(FAST, calc).await.expect("G2: Calc не получил место");
    let p = bg_gets(bg, "G2").await;
    drop((c, p));
    assert_eq!(cpu_budget::used(), 0, "G2: места не освобождены");

    // G3: пределы подняли на лету — ждущий фон берёт место по новым числам.
    let held = try_acquire(one, Tier::Background).expect("место по старому пределу");
    let bg = tokio::spawn(acquire(one, Tier::Background));
    until_waiting([0, 0, 1]).await;
    let extra = try_acquire(lim(3), Tier::Calc).expect("место по новому пределу");
    let p = bg_gets(bg, "G3").await;
    drop((held, extra, p));
    assert_eq!(cpu_budget::used(), 0, "G3: места не освобождены");
    assert_eq!(cpu_budget::snapshot().waiting, [0, 0, 0], "ждущие не сняты");
}
