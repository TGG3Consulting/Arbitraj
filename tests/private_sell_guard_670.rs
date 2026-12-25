//! Файл: tests/private_sell_guard_670.rs
//! Что проверяет: решение 670 — откат закрытой продажи: строитель, включивший его, выключается только для продаж; последнего готового
//! защита не выключает — продаже больше уйти нечем, даже когда откатов два разом; откатившаяся продажа сама не повторяется. Событие
//! владельцу — в обоих случаях.
//! Кто вызывает: cargo test. От чего зависит: tests/{private_buy_common, private_sell_common}. Настройки: числа сцены.

mod private_buy_common;
mod private_sell_common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::B256;
use serde_json::json;

use arb::core::op_error::OpError;
use arb::core::types::TradeRequest;
use arb::gateway::closed_sale::{self, Why};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::builders::ALL;
use arb::venues::bsc_dex::closed::{guard, purpose::Purpose, sale};
use arb::venues::bsc_dex::ctx::Ctx;
use private_buy_common::{Fate, HEAD, builders_on, builders_set, posts_until, set};
use private_sell_common::{attempt, events, exit, said};

/// Сколько строителей готовы для цели.
fn ready(c: &Ctx, p: Purpose) -> usize {
    ALL.iter().filter(|b| b.lane_for(c, p).is_ok()).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reverted_sale_never_leaves_the_coin_without_a_builder() {
    // (кто собрал блок, включён ли один Titan, готовы для продаж после отката).
    let all = [("Titan (titanbuilder.xyz)", false, 4), ("Titan (titanbuilder.xyz)", true, 1), ("Zeus (zeusbuilder.xyz)", false, 5)];
    for (i, (extra, alone, left)) in all.into_iter().enumerate() {
        let (w, env, nonces) = builders_on(&format!("sellguard670-{i}")).await;
        let mut out = events(&env);
        if alone {
            builders_set(&env.ctx, "channel.enabled", false).await;
            set(&env.ctx, "channel.enabled", Scope::Channel("eth_titan".into()), json!(true)).await;
        }
        *w.fate.lock().unwrap() = Fate::Reverted;
        *w.extra.lock().unwrap() = extra.into();
        let deal = format!("д670-{i}");
        let once = |req: TradeRequest| attempt(&env, &nonces, req, 1);
        let e = sale::repeat(&env, exit(&env, &deal), once).await.expect_err("откат");
        assert!(e.code == ErrorCode::SwapReverted && e.is_reverted(), "{}", e.message);
        let told = said(&mut out, "send.private_reverted", Duration::from_secs(2)).await;
        assert_eq!(told.len(), 1, "{told:?}");
        let lanes = if alone { 1 } else { 5 };
        assert_eq!((ready(&env.ctx, Purpose::Sell), ready(&env.ctx, Purpose::Buy)), (left, lanes), "{extra}, {alone}");
        assert_eq!(posts_until(&w, lanes).await.len(), lanes, "откат сам не повторяется");
    }
}

/// Решение 671: «Беру на себя» пришло, пока попытка была в полёте, и она откатилась — продажа возвращается ядру с фактом отката (газ).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_human_takes_the_coin_after_a_revert() {
    let (w, env, nonces) = builders_on("sellguard671-take").await;
    *w.fate.lock().unwrap() = Fate::Reverted;
    let once = |req: TradeRequest| attempt(&env, &nonces, req, 1);
    w.delay_ms.store(300, Ordering::SeqCst);
    let human = async {
        posts_until(&w, 1).await;
        closed_sale::ask("д671-забрать", "Т")
    };
    let (res, asked) = tokio::join!(sale::repeat(&env, exit(&env, "д671-забрать"), once), human);
    assert!(asked, "попытка в полёте — просьба принята");
    let e = res.expect_err("откат");
    assert!(e.code == ErrorCode::QueueHalted && e.is_reverted(), "{}", e.message);
    assert!(e.tx.as_ref().is_some_and(|t| t.gas_bnb.is_some()), "газ отката — в затраты сделки");
    let core = OpError::from(&e);
    assert!(!core.sent && !core.reverted(), "в полёте ничего нет, повторять нечего");
    assert_eq!((closed_sale::take("д671-забрать"), closed_sale::idle("д671-забрать")), (Some(Why::Missed), Some("Т".into())));
}

/// Готовы двое, и у обоих откат в один момент: выключается один, второй остаётся.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_reverts_at_once_leave_one_builder() {
    let (w, env, _) = builders_on("sellguard670-two").await;
    builders_set(&env.ctx, "channel.enabled", false).await;
    let mut jobs = Vec::new();
    for (i, (id, extra)) in [("eth_titan", "Titan (titanbuilder.xyz)"), ("eth_quasar", "✨ Quasar (quasar.win) ✨")].into_iter().enumerate() {
        set(&env.ctx, "channel.enabled", Scope::Channel(id.into()), json!(true)).await;
        w.by_block.lock().unwrap().insert(format!("{:#x}", HEAD + i as u64), extra.into());
    }
    assert_eq!(ready(&env.ctx, Purpose::Sell), 2);
    for i in 0..2u64 {
        let (c, stats) = (env.ctx.clone(), env.stats.clone());
        jobs.push(tokio::spawn(guard::reverted(c, stats, B256::repeat_byte(i as u8 + 1), HEAD + i, Purpose::Sell)));
    }
    for j in jobs {
        j.await.unwrap();
    }
    assert_eq!(ready(&env.ctx, Purpose::Sell), 1);
}
