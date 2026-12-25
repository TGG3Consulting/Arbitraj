//! Файл: tests/private_buy_common/many.rs
//! Что делает: одна настройка у всех строителей Ethereum сцены. Кто вызывает: тесты решений 627, 670. От чего зависит: mod.rs (set).

use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::builders;
use arb::venues::bsc_dex::ctx::Ctx;

/// Настройка `name` = `v` у всех строителей.
pub async fn builders_set(c: &Ctx, name: &str, v: bool) {
    for b in &builders::ALL {
        super::set(c, name, Scope::Channel(b.id.into()), json!(v)).await;
    }
}
