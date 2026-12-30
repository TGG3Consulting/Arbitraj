//! Файл: tests/bingx_rate_block_684.rs
//! Что делает: решение 684 — BingX понимает новый текст 100410 и ждёт срок, а не шлёт дальше. Настоящий транспорт
//! адаптера (venues/bingx/rest.rs) и локальный HTTP-сервер. Тексты ошибок записаны: новый — журнал бота 26.12.2026
//! (tests/data/bingx_100410_2026-12-26: текст из журнала бота, тело ответа целиком не записано), «rate limited» без
//! метки — 04.12.2026. HTTP-статус, обёртка {code, msg} и короткий Retry-After — проверка механизма, составлено по
//! документации (error-codes.md, rate-limits.md). Проверяется:
//! - новый текст закрывает только свой путь, второй запрос не уходит, в журнале одна запись Warn;
//! - Retry-After «эпоха вместо секунд» — не дольше 305 с, и вместе с HTTP 429;
//! - ожидание паузы — до подписи: timestamp свежий; ключ, сменённый за это время, запрос не подпишет;
//! - готовый (рыночный) ордер и вывод паузу не ждут и не уходят; прочие запросы с терпением — ждут, как раньше;
//! - пауза ставок не теряется, в том числе при пересборке подписки.
//!
//! Паузы — общие на процесс по пути, поэтому у каждого теста свои пути. Пауза 418 — на весь процесс: tests/bingx_rate_venue_684.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bingx, arb::gateway::{patience, cash_signer}, стенд bingx_rate_common.

mod bingx_rate_common;

use std::time::Duration;

use arb::core::types::{Asset, Side, TradeRequest, VenueId, WithdrawRequest};
use arb::gateway::errors::ErrorCode;
use arb::gateway::{cash_signer, patience};
use arb::venues::bingx::errors::Op;
use arb::venues::bingx::order_rules::Prepared;
use arb::venues::bingx::symbols::Symbols;
use arb::venues::bingx::{fees::Fees, market_sell, rate_pause, rest, trade, transfers};
use bingx_rate_common::*;
use reqwest::Method;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const WITHDRAW: &str = "/openApi/wallets/v1/capital/withdraw/apply";
const BALANCE: &str = "/openApi/spot/v1/account/balance";
const ORDER: &str = "/openApi/spot/v1/trade/order";
const RATES: &str = "/openApi/spot/v1/user/commissionRate";
const SYMBOLS: &str = "/openApi/spot/v1/common/symbols";
const DEPOSITS: &str = "/openApi/api/v3/capital/deposit/hisrec";
const HISTORY: &str = "/openApi/api/v3/capital/withdraw/history";
const DEPTH: &str = "/openApi/spot/v1/market/depth";

/// Живой случай 26.12.2026: третий вывод отказан на 300 с. Метка из записи для часов теста — в прошлом: срок из «(in 300s)».
#[tokio::test]
async fn new_text_closes_only_its_path() {
    let (ctx, srv) = start("new").await;
    srv.on(WITHDRAW, vec![(200, None, recorded(1))]);
    let send = || rest::signed(&ctx, Method::POST, WITHDRAW, vec![], Op::Withdraw);
    let e = send().await.unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited, "{}", e.message);
    let left = rate_pause::pause_left_ms(WITHDRAW);
    assert!((280_000..=305_000).contains(&left), "{left}");
    for _ in 0..3 {
        let e = send().await.unwrap_err();
        assert_eq!(e.code, ErrorCode::RateLimited);
        assert!(e.message.contains("закрыт биржей"), "{}", e.message);
    }
    assert_eq!(srv.of(WITHDRAW).len(), 1, "во время блокировки не шлём");
    assert!(
        rate_pause::pause_left_ms("/openApi/spot/v1/trade/query") <= 0,
        "другой путь открыт"
    );
    // Вывод адаптера с терпением (кнопка): отказ сразу, хотя терпения хватило бы на всю блокировку.
    let req = WithdrawRequest {
        venue: VenueId("bingx".into()),
        asset: Asset {
            chain: None,
            ticker: "NEMS".into(),
            contract: None,
        },
        network: "BEP20".into(),
        address: "адрес".into(),
        amount: Decimal::from(115),
        deal_id: "t684".into(),
    };
    let long = Duration::from_secs(400);
    let e = patience::scope(long, transfers::withdraw(&ctx, &Default::default(), req))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited, "{}", e.message);
    assert_eq!(srv.of(WITHDRAW).len(), 1, "вывод не ушёл");
    let w = warned(&ctx).await;
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("HTTP 200, Retry-After: нет"), "{}", w[0]);
}

/// Retry-After «эпоха вместо секунд»: и блокировка 100410, и пауза 429 — не дольше 305 с.
#[tokio::test]
async fn huge_retry_after_is_capped() {
    let (ctx, srv) = start("cap").await;
    srv.on(SYMBOLS, vec![(429, Some(1_797_415_006), NO_MARK.into())]);
    let e = rest::public(&ctx, SYMBOLS, vec![]).await.unwrap_err();
    assert!(
        e.message.contains("305000 мс (Retry-After)"),
        "{}",
        e.message
    );
    let left = rate_pause::pause_left_ms(SYMBOLS);
    assert!((280_000..=305_000).contains(&left), "{left}");
}

/// Терпеливый запрос ждёт до подписи: timestamp — после конца паузы. Без терпения — отказ сразу. Публичный — тоже ждёт.
#[tokio::test]
async fn signature_is_made_after_the_wait() {
    let (ctx, srv) = start("sign").await;
    let answers = || vec![(200, Some(2), NO_MARK.into()), (200, None, EMPTY.into())];
    srv.on(BALANCE, answers());
    let t0 = chrono::Utc::now().timestamp_millis();
    get(&ctx, BALANCE).await.unwrap_err();
    let e = get(&ctx, BALANCE).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited);
    assert_eq!(srv.of(BALANCE).len(), 1, "автоматика не ждёт и не шлёт");
    let long = Duration::from_secs(20);
    patience::scope(long, get(&ctx, BALANCE)).await.unwrap();
    let seen = srv.of(BALANCE);
    assert_eq!(seen.len(), 2);
    let stamp: i64 = seen[1]
        .split(['?', '&'])
        .find_map(|p| p.strip_prefix("timestamp="))
        .unwrap()
        .parse()
        .unwrap();
    // Пауза 2 с началась не раньше t0; 100 мс — на подстройку часов машины.
    assert!(stamp >= t0 + 1_900, "подпись старая: {}", stamp - t0);

    srv.on(DEPTH, answers());
    rest::public(&ctx, DEPTH, vec![]).await.unwrap_err();
    patience::scope(long, rest::public(&ctx, DEPTH, vec![]))
        .await
        .unwrap();
    assert_eq!(srv.of(DEPTH).len(), 2);
}

/// Ключ сменили, пока запрос ждал: в области проверенного счёта — отказ, запроса нет.
#[tokio::test]
async fn key_changed_during_the_wait_is_refused() {
    let (ctx, srv) = start("key").await;
    srv.on(
        DEPOSITS,
        vec![(200, Some(2), NO_MARK.into()), (200, None, EMPTY.into())],
    );
    get(&ctx, DEPOSITS).await.unwrap_err();
    let print = hex::encode(Sha256::digest(b"k"));
    let wait = patience::scope(Duration::from_secs(20), get(&ctx, DEPOSITS));
    let other = Some(Zeroizing::new("other".to_string()));
    let (r, changed) = tokio::join!(
        cash_signer::scope(print, wait),
        ctx.vault.change(pw(), "bingx.api_key", other, KDF)
    );
    changed.unwrap();
    let e = r.unwrap_err();
    assert_eq!(e.code, ErrorCode::NotConfigured, "{}", e.message);
    assert_eq!(srv.of(DEPOSITS).len(), 1, "чужим ключом не отправлено");
}

/// Рыночный ордер во время паузы: отказ сразу даже с терпением, ордера нет. Обычный запрос того же пути — ждёт и уходит.
#[tokio::test]
async fn market_order_never_waits() {
    let (ctx, srv) = start("market").await;
    srv.on(
        ORDER,
        vec![(200, Some(3), NO_MARK.into()), (200, None, EMPTY.into())],
    );
    let plain = || rest::signed(&ctx, Method::POST, ORDER, vec![], Op::Trade);
    plain().await.unwrap_err();
    let qty = Decimal::from(115);
    let p = Prepared {
        symbol: "NEMS-USDT".into(),
        qty,
        price: Decimal::new(1557, 4),
        params: market_sell::params("NEMS-USDT", qty, "t684"),
        client_id: "t684".into(),
    };
    let req = TradeRequest {
        venue: VenueId("bingx".into()),
        asset: Asset {
            chain: None,
            ticker: "NEMS".into(),
            contract: None,
        },
        side: Side::Sell,
        qty,
        worst_price: arb::core::types::OwnPx::for_test(Decimal::new(1557, 4)),
        deal_id: "t684".into(),
        route: None,
        exit_position: true,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    };
    let long = Duration::from_secs(20);
    let symbols = Symbols::default();
    let e = patience::scope(long, trade::trade(&ctx, &symbols, req, Some(p)))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited, "{}", e.message);
    assert!(rate_pause::pause_left_ms(ORDER) > 0, "конца паузы не ждали");
    assert_eq!(srv.of(ORDER).len(), 1, "ордер не ушёл");
    patience::scope(long, plain()).await.unwrap();
    assert_eq!(srv.of(ORDER).len(), 2);
}

/// Ставки: путь закрыт, подписку пересобрали (новый круг) — первый же отказ приходит без запроса и без метки в тексте.
/// venue.fee_retry_s не задана: раньше круг прерывался до venue.fee_cache_s (час), теперь ставка приходит сразу после паузы.
#[tokio::test]
async fn fee_pause_survives_resubscribe() {
    let (ctx, srv) = start("fees").await;
    srv.on(
        RATES,
        vec![
            (200, Some(2), NO_MARK.into()),
            (200, None, RATES_DOC.into()),
        ],
    );
    let fees = Fees::default();
    let run = || {
        tokio::spawn(
            fees.clone()
                .refresh_loop(ctx.clone(), vec!["CAKE-USDT".into()]),
        )
    };
    let first = run();
    until(|| rate_pause::pause_left_ms(RATES) > 0).await;
    first.abort();
    let second = run();
    until(|| fees.get(&ctx, "CAKE-USDT").is_ok()).await;
    second.abort();
    assert_eq!(srv.of(RATES).len(), 2, "во время паузы не спрашивали");
}

/// Записи Warn: ответ без срока — статус в журнале, паузы нет; биржа снова сменила слова перед меткой (записанный текст
/// 26.12 с изменённым ключом — проверка механизма) — одна запись «текст сменился» на процесс.
#[tokio::test]
async fn unknown_texts_are_logged() {
    let (ctx, srv) = start("log").await;
    let changed = recorded(1)
        .replace("retry after", "wait until")
        .replace(" (in 300s)", "");
    srv.on(
        HISTORY,
        vec![(200, None, NO_MARK.into()), (200, None, changed)],
    );
    for _ in 0..3 {
        let e = get(&ctx, HISTORY).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::RateLimited, "{}", e.message);
    }
    assert_eq!(srv.of(HISTORY).len(), 3, "срока нет — паузы нет");
    let w = warned(&ctx).await;
    let count = |t: &str| w.iter().filter(|m| m.contains(t)).count();
    assert_eq!(count("текст кода 100410 сменился"), 1, "{w:?}");
    assert_eq!(count("без срока — паузы нет; HTTP 200"), 2, "{w:?}");
}
