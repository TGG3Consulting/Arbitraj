//! Файл: tests/restarted_624/mod.rs
//! Что делает: решение 624 — запуск ядра со сделкой, чей возврат USDT прерван перезапуском (вынесено из
//! tests/core_coin_reentry_t179.rs).
//! Кто вызывает: tests/core_coin_reentry_t179.rs. От чего зависит: arb::core.

use std::time::Duration;

use arb::core::Core;
use arb::core::cash_return_state::{UsdtReturn, restart};
use arb::core::deal::Deal;
use arb::core::ledger::save;

/// Запуск с этой сделкой: вывод принят, спросить о нём некого (площадок нет) — «не вернулись» (решение 624).
pub async fn restarted(core: &Core, mut x: Deal) -> Deal {
    let mut batch = restart::Batch::default();
    assert!(restart::part(core, &mut x, &mut batch));
    save(core, &x).await;
    batch.start(core);
    for _ in 0..500 {
        let now = core.inner.deals.lock().unwrap().get(&x.id).cloned().unwrap();
        if matches!(now.usdt_return, Some(UsdtReturn::NotReturned { .. })) {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("ждали «не вернулись»: {:?}", x.usdt_return);
}
