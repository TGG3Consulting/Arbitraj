//! Файл: venues/bsc_dex/venue_sell_for_tests.rs
//! Что проверяет: решение 770, review-p43 Н4 — продажа за R узнаётся по самому запросу (venue_sell_for.rs is): и сразу после перезапуска, когда ни списка монет,
//! ни адреса расчётной монеты ещё нет. Сама продажа и разбор исхода — tests/multicur_sell_for_770.rs.
//! Кто вызывает: cargo test. От чего зависит: settings_epoch_tests.rs (ctx), parts.rs. Настроек нет.

use alloy_primitives::Address;

use super::super::parts::Parts;
use super::super::settings_epoch::tests::ctx;
use super::is;
use crate::core::types::{Asset, Cash};
use crate::settings::scope::Scope;

#[tokio::test]
async fn sale_for_r_is_known_before_the_token_list() {
    let (d, r) = (Address::repeat_byte(1), Address::repeat_byte(2));
    let cash = |a| Cash::Token(Box::new(("X".into(), a)));
    let c = ctx("sell-for-is").await;
    let own = Scope::Venue("bsc_dex".into());
    c.settings.set("venue.quote_asset", own, Some(serde_json::json!("USDT")), "тест").await.unwrap();
    let p = Parts::new(c);
    assert!(p.tokens.usdt(&p.ctx).is_err());
    assert!(is(&p, &cash(r)) && !is(&p, &Cash::Base));
    p.tokens.set(&[Asset { chain: None, ticker: "USDT".into(), contract: Some(d) }]);
    assert_eq!(p.tokens.usdt(&p.ctx).unwrap(), d);
    assert!(is(&p, &cash(r)) && !is(&p, &cash(d)) && !is(&p, &Cash::Base));
}
