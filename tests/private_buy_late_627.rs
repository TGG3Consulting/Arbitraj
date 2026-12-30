//! Файл: tests/private_buy_late_627.rs
//! Что делает: решение 627 — невход закрытой покупки, выясненный после слежения, и защиты вокруг него: очередь снимается
//! сама; ядро считает доказанный невход окончательным; покупка, вошедшая после закрытия сделки, ставит стоп монеты; предел
//! невходов подряд; продажа во время медленного ответа строителя ждёт и проходит; прерванная отправка останавливает очередь.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::venues::bsc_dex::closed. Настройки: числа сцены.

mod private_buy_common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;

use arb::core::coin_key::scope_id;
use arb::core::outcome_resolve::definitive;
use arb::core::types::{Side, TradeRequest, TxOutcome};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::{builders, late, path, stop};
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::wallet::closed_row;
use private_buy_common::{Fate, HEAD, NONCE, builders_on, coin, posts, posts_until, set, swap_of};

const TITAN: &str = "Titan (titanbuilder.xyz)";

/// Ждёт условия до 5 с. Паника — не дождались.
macro_rules! until {
    ($what:expr, $ok:expr) => {
        for i in 0.. {
            if $ok {
                break;
            }
            assert!(i < 500, "не дождались: {}", $what);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
}

async fn venue_int(c: &Ctx, name: &str, n: u64) {
    set(c, name, Scope::Venue("eth_dex".into()), json!(n)).await;
}

/// Запрос покупки монеты `tag`.
fn buy_of(tag: u8) -> TradeRequest {
    let (qty, worst_price) = (rust_decimal::Decimal::ONE, rust_decimal::Decimal::ONE);
    let (venue, deal_id) = (arb::core::types::VenueId("eth_dex".into()), "д".into());
    TradeRequest { venue, asset: coin(tag), side: Side::Buy, qty, worst_price: arb::core::types::OwnPx::for_test(worst_price), deal_id, route: None, exit_position: false, remeasure: None, cash: arb::core::types::Cash::Base, client_id: None }
}

fn late_buy(c: &Ctx, tag: u8) -> Option<String> {
    let v = c.settings.get_exact("coin.late_buy", &Scope::Coin(scope_id(&coin(tag))))?;
    v.as_str().map(str::to_string)
}

/// Узел молчал — «исход неизвестен», очередь стоит. Узел ожил: очередь снята сама, сделка получает окончательный невход.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proven_miss_frees_the_wallet_and_never_goes_to_a_human() {
    let (w, env, nonces) = builders_on("late-free").await;
    venue_int(&env.ctx, "send.queue_max_wait_s", 1).await;
    *w.fate.lock().unwrap() = Fate::Lagging;
    let e = swap_of(&env, &nonces, Side::Buy, 1).await.err().expect("узел молчал");
    assert_eq!(e.code, ErrorCode::OutcomeUnknown);
    let hash = e.tx.as_ref().unwrap().hash;
    let mut p = Parts::new(env.ctx.clone());
    (p.heads, p.nonces, p.stats) = (env.heads.clone(), nonces.clone(), env.stats.clone());
    // Не доказано — не окончательно: ядро спросит ещё.
    assert!(!matches!(late::trade(&p, &Default::default(), (hash, NONCE)).await, Err(e) if definitive(&e)));

    *w.fate.lock().unwrap() = Fate::Missed;
    until!("очередь снята", nonces.not_halted(&env.ctx).is_ok());
    let x = late::trade(&p, &Default::default(), (hash, NONCE)).await.expect_err("невход доказан");
    assert_eq!((x.code, x.tx.as_ref().unwrap().outcome), (ErrorCode::TxNotIncluded, TxOutcome::NotIncluded));
    assert!(definitive(&x));
    // Без метки та же «не вошла» окончательной не считается — как у остальных сетей.
    let mut bare = x.clone();
    bare.raw = None;
    assert!(!definitive(&bare));
    // Ни одной отмены.
    assert_eq!(posts(&w, 5).await.len(), 5);

    // Под наблюдением, пока целевой блок не окончателен.
    until!("невход записан", closed_row::load(&env.ctx).await.is_some_and(|r| r.missed.len() == 1));
    w.finalized.store(HEAD + 1, Ordering::SeqCst);
    until!("проверка кончилась", closed_row::load(&env.ctx).await.is_some_and(|r| r.missed.is_empty()));
    assert_eq!(late_buy(&env.ctx, 1), None);
}

/// Перестройка цепи: покупка вошла после закрытия сделки. Покупки монеты стоят до ответа человека, продажи идут.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn purchase_that_landed_after_the_deal_closed_stops_new_ones() {
    let (w, env, nonces) = builders_on("late-land").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let done = swap_of(&env, &nonces, Side::Buy, 2).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::NotIncluded);
    *w.fate.lock().unwrap() = Fate::Included;
    until!("стоп монеты", late_buy(&env.ctx, 2).is_some());
    assert!(late_buy(&env.ctx, 2).unwrap().contains(&format!("{:#x}", done.chain.hash)));

    // Стоп проверяет вход площадки (venue.rs trade_logs) — для любого исполнителя, в том числе подписанных котировок.
    let e = stop::late(&env.ctx, &buy_of(2)).expect_err("покупки монеты стоят");
    assert_eq!(e.code, ErrorCode::NotApplicable);
    assert!(stop::late(&env.ctx, &TradeRequest { side: Side::Sell, ..buy_of(2) }).is_ok(), "продажи идут");
    assert!(stop::late(&env.ctx, &buy_of(3)).is_ok(), "другая монета не стоит");
    swap_of(&env, &nonces, Side::Sell, 2).await.unwrap_or_else(|e| panic!("продажа: {}", e.message));
    // Человек разобрался и очистил настройку.
    env.ctx.settings.set("coin.late_buy", Scope::Coin(scope_id(&coin(2))), None, "тест").await.unwrap();
    assert!(stop::late(&env.ctx, &buy_of(2)).is_ok());
}

/// Следующая покупка с тем же nonce не вошла, потому что место заняла прежняя: итог — «не вошла», газ прежней — не её.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn next_purchase_sees_the_old_one_on_its_nonce() {
    let (w, env, nonces) = builders_on("late-prior").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let old = swap_of(&env, &nonces, Side::Buy, 4).await.unwrap_or_else(|e| panic!("{}", e.message));
    // Слежение начнётся, когда строители ответят, — цепь успеет перестроиться.
    w.delay_ms.store(300, Ordering::SeqCst);
    let next = tokio::spawn({
        let (env, nonces) = (env.clone(), nonces.clone());
        async move { swap_of(&env, &nonces, Side::Buy, 5).await }
    });
    until!("вторая покупка ушла", w.posts.lock().unwrap().len() == 10);
    *w.fate.lock().unwrap() = Fate::First;
    let next = next.await.unwrap().unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(next.chain.outcome, TxOutcome::NotIncluded);
    assert_eq!((next.chain.cancel_hash, next.chain.cancel_gas_bnb), (Some(old.chain.hash), None));
    until!("стоп первой монеты", late_buy(&env.ctx, 4).is_some());
    assert_eq!(late_buy(&env.ctx, 5), None);
}

/// Невходы подряд в блоках своих строителей — пауза монеты; в чужих — не считаются.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn misses_in_a_row_pause_the_coin() {
    let (w, env, nonces) = builders_on("late-row").await;
    venue_int(&env.ctx, "send.private_miss_max", 1).await;
    venue_int(&env.ctx, "send.private_miss_pause_s", 600).await;
    *w.fate.lock().unwrap() = Fate::Missed;
    *w.extra.lock().unwrap() = "Zeus (zeusbuilder.xyz)".into();
    swap_of(&env, &nonces, Side::Buy, 6).await.unwrap_or_else(|e| panic!("{}", e.message));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(stop::paused(&env.ctx, &coin(6)).is_ok(), "блок собрал чужой строитель");
    *w.extra.lock().unwrap() = TITAN.into();
    swap_of(&env, &nonces, Side::Buy, 6).await.unwrap_or_else(|e| panic!("{}", e.message));
    until!("пауза монеты", stop::paused(&env.ctx, &coin(6)).is_err());
    assert!(stop::paused(&env.ctx, &coin(7)).is_ok());
}

/// Строители отвечают медленно: продажа другой сделки того же кошелька не получает отказ, а ждёт очереди и уходит.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sale_waits_for_a_slow_builder_instead_of_being_refused() {
    let (w, env, nonces) = builders_on("late-slow").await;
    w.delay_ms.store(1000, Ordering::SeqCst);
    let buy = tokio::spawn({
        let (env, nonces) = (env.clone(), nonces.clone());
        async move { swap_of(&env, &nonces, Side::Buy, 8).await }
    });
    until!("бандлы ушли", w.posts.lock().unwrap().len() == 5);
    assert!(nonces.not_halted(&env.ctx).is_ok(), "очередь занята, а не остановлена");
    let sale = swap_of(&env, &nonces, Side::Sell, 9).await.unwrap_or_else(|e| panic!("продажа: {}", e.message));
    assert_eq!((sale.chain.outcome, sale.chain.nonce), (TxOutcome::Included, NONCE + 1));
    let buy = buy.await.unwrap().unwrap_or_else(|e| panic!("покупка: {}", e.message));
    assert_eq!((buy.chain.outcome, buy.chain.nonce), (TxOutcome::Included, NONCE));
    assert!(posts_until(&w, 10).await.iter().all(|(id, _)| id != "ethereum_public"));
}

/// Отправку прервали, пока строители думали: бандл мог дойти — очередь остановлена, а не свободна.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn aborted_sending_halts_the_wallet() {
    let (w, env, nonces) = builders_on("late-abort").await;
    w.delay_ms.store(3000, Ordering::SeqCst);
    let buy = tokio::spawn({
        let (env, nonces) = (env.clone(), nonces.clone());
        async move { swap_of(&env, &nonces, Side::Buy, 10).await }
    });
    until!("бандлы ушли", w.posts.lock().unwrap().len() == 5);
    buy.abort();
    assert!(buy.await.err().expect("задача снята").is_cancelled());
    assert!(nonces.not_halted(&env.ctx).is_err());
}

/// Строители выключились между выбором пути и отправкой: не отправлено ни им, ни в открытый канал.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn builders_switched_off_during_the_trade_get_nothing() {
    let (w, env, nonces) = builders_on("late-off").await;
    let slot = nonces.acquire(&env.ctx).await.unwrap();
    let (at, parse) = (&env, Default::default());
    let run = |req: TradeRequest| async move {
        for b in &builders::ALL {
            set(&at.ctx, "channel.enabled", Scope::Channel(b.id.into()), json!(false)).await;
        }
        let call = (alloy_primitives::Address::repeat_byte(0x42), vec![1].into(), alloy_primitives::U256::ZERO);
        path::submit(at, &slot, call, None, None, (&req, &parse)).await
    };
    let e = path::trade(&env.ctx, buy_of(11), run).await.err().expect("отправлять некому");
    assert_eq!(e.code, ErrorCode::NotApplicable, "{}", e.message);
    assert!(posts_until(&w, 0).await.is_empty());
}
