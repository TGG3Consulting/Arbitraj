//! Файл: tests/cpu_tier_inherit_618.rs
//! Что проверяет: решение 618 (К10) — дочерняя задача, запущенная через urgency::inherit, считает котировки ярусом
//! процессора родителя (gateway/cpu_budget.rs carry): у сделки — Deal, а не Calc. Без inherit — фон; ярус не задан —
//! прежнее правило по классу; ярус фона у родителя остаётся фоном; признак финальной котировки сильнее.
//! Кто вызывает: cargo test. От чего зависит: arb::gateway::{urgency, cpu_budget}.

use arb::gateway::cpu_budget::{Tier, scope as tier, tier_of};
use arb::gateway::urgency::{self, Urgency, inherit, is_set};

/// Ярус обычной котировки в дочерней задаче.
async fn child(carried: bool) -> Tier {
    let work = async { tier_of(is_set(), false) };
    let job = if carried {
        tokio::spawn(inherit(work))
    } else {
        tokio::spawn(work)
    };
    job.await.unwrap()
}

#[tokio::test]
async fn child_task_keeps_the_deal_tier() {
    let trade = |carried| urgency::scope(Urgency::Trade, child(carried));
    assert_eq!(tier(Tier::Deal, trade(true)).await, Tier::Deal);
    assert_eq!(tier(Tier::Deal, trade(false)).await, Tier::Background);
    // Внук — тоже.
    let grand = tier(Tier::Deal, async {
        tokio::spawn(inherit(child(true))).await.unwrap()
    });
    assert_eq!(grand.await, Tier::Deal);
    // Ярус не задан: класс Trade — кандидат, без класса — фон.
    assert_eq!(trade(true).await, Tier::Calc);
    assert_eq!(child(true).await, Tier::Background);
    // Фоновый родитель сделкой не становится; финальная котировка — всегда сделка.
    assert_eq!(tier(Tier::Background, trade(true)).await, Tier::Background);
    let fin = tier(Tier::Background, async { tier_of(is_set(), true) });
    assert_eq!(fin.await, Tier::Deal);
}
