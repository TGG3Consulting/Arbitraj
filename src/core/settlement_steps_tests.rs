//! Файл: core/settlement_steps_tests.rs
//! Что делает: прогон денежного шага вывода круга Base (settlement_withdrawal.rs withdraw — общий для вывода монеты
//! в ноге Return и вывода USDC в ноге Fund, и для обеих сторон всех бирж с кругом) по веткам ответа площадки и с
//! перезапуском посередине (новое ядро на той же базе arb.sqlite + ledger.sqlite): принят; однозначный отказ; удержание
//! (WithdrawLocked); исход неизвестен (вывод не найден / найден / найден с окончательным отказом); отклонён после
//! принятия. Каждая проверка говорит,
//! на каком шаге и что не так. Биржи с кругом (contract.rs supports_settlement_*): binance, bingx, bitget, bybit, gate,
//! htx, kucoin, mexc, poloniex, xt — для каждой тот же путь ядра (синтетическая биржа по контракту шлюза).
//! Форма записей конкретных бирж — тесты адаптеров (venues/<биржа>/...).
//! Кто вызывает: cargo test.
//! От чего зависит: test_core.rs, settlement_steps_test_venue.rs, settlement_withdrawal.rs, settlement_effect.rs.
use super::settlement_market::Market;
use super::types::{Asset, ChainId, DexAccountId, VenueId, WithdrawRequest};
use crate::gateway::errors::ErrorCode;
use rust_decimal::Decimal;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::Ordering};

#[path = "settlement_steps_test_venue.rs"]
mod venue;
use venue::{Later, Post, Sender};

const VENUES: [&str; 10] = [
    "binance", "bingx", "bitget", "bybit", "gate", "htx", "kucoin", "mexc", "poloniex", "xt",
];

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "arb-settle-steps-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn usdc() -> Asset {
    Asset {
        chain: Some(ChainId("base".into())),
        ticker: "USDC".into(),
        contract: "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".parse().ok(),
    }
}

fn market(cex: &str) -> Market {
    Market {
        dex: VenueId("base_dex".into()),
        chain: ChainId("base".into()),
        evm_chain_id: 8453,
        cex_network: "BASE".into(),
        cex: VenueId(cex.into()),
        asset: usdc(),
        cex_asset_symbol: None,
        quote: "USDT".into(),
    }
}

fn request(cex: &str) -> WithdrawRequest {
    WithdrawRequest {
        venue: VenueId(cex.into()),
        asset: usdc(),
        network: "BASE".into(),
        address: "0xa9c3cacff416e644dec51986dfd0e17cc2132817".into(),
        amount: Decimal::from(25),
        deal_id: "20261129STEP".into(),
    }
}

/// Один проход шага вывода на ядре (база в `dir`): новое ядро = перезапуск. Возвращает: итог шага и «живая запись».
async fn pass(dir: &Path, s: &Arc<Sender>) -> (Result<String, (ErrorCode, String)>, bool, bool) {
    let core = super::test_core::open(dir).await;
    let cex = s.venue.0.clone();
    let (m, req, acc) = (market(&cex), request(&cex), DexAccountId("w5".into()));
    let db = &core.inner.deps.db;
    let to = m.dex.clone();
    let r = super::settlement_effect::withdraw(
        db,
        (&m, &usdc()),
        s.as_ref(),
        &req,
        &to,
        Some(&acc),
        None,
    )
    .await
    .map(|t| t.venue_ref)
    .map_err(|e| (e.code, e.message));
    let live = super::settlement_effect::previous_withdrawal(
        db,
        &m,
        &req.deal_id,
        &m.cex,
        &to,
        Some(&acc),
    )
    .await
    .unwrap()
    .is_some();
    let refused =
        super::settlement_effect::refused_withdrawal(db, &m, &req.deal_id, &m.cex, &to, Some(&acc))
            .await
            .unwrap();
    (r, live, refused)
}

#[tokio::test]
async fn accepted_then_restart_returns_saved_result_without_second_post() {
    for v in VENUES {
        let (d, s) = (dir(), Arc::new(Sender::new(v, Post::Accepted, Later::Sent)));
        let (first, live, _) = pass(&d, &s).await;
        let id = first.unwrap_or_else(|e| panic!("{v}: вывод принят, а шаг отказал: {e:?}"));
        assert!(live, "{v}: принятый вывод — живая запись шага");
        let (again, _, _) = pass(&d, &s).await;
        assert_eq!(
            again.ok(),
            Some(id),
            "{v}: после перезапуска — тот же вывод"
        );
        assert_eq!(
            s.posts.load(Ordering::SeqCst),
            1,
            "{v}: двойной вывод после перезапуска"
        );
    }
}

#[tokio::test]
async fn explicit_refusal_and_lock_close_the_step_and_allow_a_new_attempt() {
    for (v, post) in VENUES
        .iter()
        .flat_map(|v| [(*v, Post::Refused), (*v, Post::Locked)])
    {
        let (d, s) = (dir(), Arc::new(Sender::new(v, post, Later::Sent)));
        let (first, live, refused) = pass(&d, &s).await;
        assert!(first.is_err(), "{v}: отказ площадки должен вернуть ошибку");
        // Живой KOR 29.11.2026: раньше запись оставалась и следующий проход ждал «зарегистрирован» без конца.
        assert!(
            !live,
            "{v}: отказ POST — запись шага должна уйти в архив («не ушёл»)"
        );
        assert!(refused, "{v}: отказ должен быть виден (refused_withdrawal)");
        *s.post.lock().unwrap() = Post::Accepted;
        let (again, live, _) = pass(&d, &s).await;
        assert!(
            again.is_ok() && live,
            "{v}: после отказа — новая попытка (повтор / удержание снято)"
        );
        assert_eq!(
            s.posts.load(Ordering::SeqCst),
            2,
            "{v}: ровно одна новая попытка"
        );
    }
}

#[tokio::test]
async fn unknown_outcome_waits_and_is_resolved_by_own_id() {
    for v in VENUES {
        let (d, s) = (
            dir(),
            Arc::new(Sender::new(v, Post::Unknown, Later::NotFound)),
        );
        let (first, live, refused) = pass(&d, &s).await;
        assert_eq!(
            first.err().map(|e| e.0),
            Some(ErrorCode::OutcomeUnknown),
            "{v}: исход неизвестен"
        );
        assert!(
            live && !refused,
            "{v}: неизвестный исход — запись остаётся для сверки"
        );
        let (again, live, _) = pass(&d, &s).await;
        let text = again.err().map(|e| e.1).unwrap_or_default();
        assert!(
            text.contains("статус ещё не подтверждён") && live,
            "{v}: не найден — ждём: {text}"
        );
        *s.later.lock().unwrap() = Later::Sent;
        let (found, _, _) = pass(&d, &s).await;
        assert!(found.is_ok(), "{v}: найден по своему ID — шаг продолжается");
        assert_eq!(
            s.posts.load(Ordering::SeqCst),
            1,
            "{v}: неизвестный исход не даёт второго POST"
        );
    }
}

#[tokio::test]
async fn rejected_after_acceptance_closes_the_committed_step() {
    for v in VENUES {
        let (d, s) = (
            dir(),
            Arc::new(Sender::new(v, Post::Accepted, Later::Rejected)),
        );
        let (first, live, _) = pass(&d, &s).await;
        assert!(first.is_ok() && live, "{v}: вывод принят");
        let text = {
            // Тот же вызов, что settlement_transfer.rs current при статусе Rejected (новое ядро — перезапуск).
            let core = super::test_core::open(&d).await;
            let m = market(v);
            let acc = DexAccountId("w5".into());
            let db = &core.inner.deps.db;
            let why = "отклонён после принятия".to_string();
            let ids = (&m, "20261129STEP");
            super::settlement_effect::close_refused(db, ids, (&m.cex, &m.dex), Some(&acc), why)
                .await
        };
        assert_eq!(
            text, "отклонён после принятия",
            "{v}: запись не закрылась: {text}"
        );
        let (_, live, refused) = pass(&d, &s).await;
        assert!(refused, "{v}: отказ после принятия виден");
        // Новый проход отправил новую попытку (деньги вернулись на счёт): запись снова живая, POST второй.
        assert!(
            live && s.posts.load(Ordering::SeqCst) == 2,
            "{v}: после отказа — одна новая попытка"
        );
    }
}

/// Решение арбитра 29.11.2026: исход POST неизвестен, поиск по своему ID нашёл вывод с окончательным отказом — запись
/// в архив, как отказ POST; дальше «не ушёл» и одна новая попытка (раньше ошибка повторялась на каждом проходе).
#[tokio::test]
async fn unknown_then_found_rejected_closes_the_step() {
    for v in VENUES {
        let (d, s) = (
            dir(),
            Arc::new(Sender::new(v, Post::Unknown, Later::FoundRejected)),
        );
        let (first, live, _) = pass(&d, &s).await;
        assert!(
            first.is_err() && live,
            "{v}: исход неизвестен — запись остаётся"
        );
        let (again, live, refused) = pass(&d, &s).await;
        let code = again.err().map(|e| e.0);
        assert_eq!(
            code,
            Some(ErrorCode::WithdrawRejected),
            "{v}: найден отказ — ошибка отказа"
        );
        assert!(
            !live && refused,
            "{v}: найденный отказ — запись в архиве («не ушёл»)"
        );
        *s.post.lock().unwrap() = Post::Accepted;
        let (next, live, _) = pass(&d, &s).await;
        assert!(next.is_ok() && live, "{v}: после отказа — новая попытка");
        assert_eq!(
            s.posts.load(Ordering::SeqCst),
            2,
            "{v}: ровно одна новая попытка"
        );
    }
}

/// Решение 515: отказ на сам POST — в архиве попытки код ошибки (после перезапуска), отказ после принятия — без кода.
#[tokio::test]
async fn post_refusal_code_survives_restart_and_acceptance_has_none() {
    let read = |d: PathBuf| async move {
        let core = super::test_core::open(&d).await;
        let (m, acc) = (market("bingx"), DexAccountId("w5".into()));
        let db = &core.inner.deps.db;
        super::settlement_effect::last_refusal(db, &m, "20261129STEP", &m.cex, &m.dex, Some(&acc))
            .await
            .unwrap()
            .and_then(|(_, code)| code)
    };
    let (d, s) = (dir(), Arc::new(Sender::new("bingx", Post::Locked, Later::Sent)));
    let _ = pass(&d, &s).await;
    assert_eq!(read(d).await, Some(ErrorCode::WithdrawLocked));
    let (d, s) = (dir(), Arc::new(Sender::new("bingx", Post::Accepted, Later::Rejected)));
    let _ = pass(&d, &s).await;
    {
        let core = super::test_core::open(&d).await;
        let (m, acc) = (market("bingx"), DexAccountId("w5".into()));
        let db = &core.inner.deps.db;
        let ids = (&m, "20261129STEP");
        super::settlement_effect::close_refused(db, ids, (&m.cex, &m.dex), Some(&acc), "x".into()).await;
    }
    assert_eq!(read(d).await, None);
}
