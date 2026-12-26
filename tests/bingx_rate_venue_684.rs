//! Файл: tests/bingx_rate_venue_684.rs
//! Что делает: решение 684 — HTTP 418 (пауза всей биржи) вместе с кодом 100410 и ставки комиссии во время пауз 429 и
//! 418. Настоящий транспорт адаптера и локальный сервер; HTTP-статусы и Retry-After — проверка механизма, составлено по
//! документации (error-codes.md, rate-limits.md), живых таких ответов нет. Один тест на файл: пауза 418 — на весь процесс.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bingx, стенд bingx_rate_common.

mod bingx_rate_common;

use arb::gateway::errors::ErrorCode;
use arb::storage::journal::Level;
use arb::venues::bingx::fees::Fees;
use arb::venues::bingx::rate_pause;
use bingx_rate_common::*;

const BALANCE: &str = "/openApi/spot/v1/account/balance";
const QUERY: &str = "/openApi/spot/v1/trade/query";
const RATES: &str = "/openApi/spot/v1/user/commissionRate";

#[tokio::test]
async fn venue_ban_with_block_and_fees() {
    let (ctx, srv) = start("venue").await;
    // Ставки при 429 без кода 100410: ждут паузу пути (venue.fee_retry_s не задана), а не полный круг в час.
    srv.on(
        RATES,
        vec![(429, Some(2), "{}".into()), (200, None, RATES_DOC.into())],
    );
    let run = |f: &Fees| {
        tokio::spawn(
            f.clone()
                .refresh_loop(ctx.clone(), vec!["CAKE-USDT".into()]),
        )
    };
    let fees = Fees::default();
    let job = run(&fees);
    until(|| fees.get(&ctx, "CAKE-USDT").is_ok()).await;
    job.abort();
    assert_eq!(srv.of(RATES).len(), 2);

    // 418 с текстом 100410 от 26.12: биржа закрыта по Retry-After, а сам путь — на 300 с из текста.
    srv.on(
        BALANCE,
        vec![(418, Some(3), recorded(1)), (200, None, EMPTY.into())],
    );
    srv.on(QUERY, vec![(200, None, EMPTY.into())]);
    get(&ctx, BALANCE).await.unwrap_err();
    let venue = rate_pause::pause_left_ms(QUERY);
    assert!((1..=3_000).contains(&venue), "{venue}");
    let path = rate_pause::pause_left_ms(BALANCE);
    assert!((280_000..=305_000).contains(&path), "{path}");
    let e = get(&ctx, QUERY).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited);
    assert!(e.message.contains("HTTP 418"), "{}", e.message);
    assert!(srv.of(QUERY).is_empty(), "во время бана не шлём");
    let all = ctx.journal.list(500, None).await.unwrap();
    let bans = all
        .iter()
        .filter(|e| e.kind == "venue.rate_limit" && e.level == Level::Error);
    assert_eq!(bans.count(), 1);

    // Ставки во время 418: первый запрос — только после конца паузы биржи.
    let fees = Fees::default();
    let job = run(&fees);
    until(|| fees.get(&ctx, "CAKE-USDT").is_ok()).await;
    job.abort();
    assert_eq!(srv.of(RATES).len(), 3, "во время бана ставки не спрашивали");
    get(&ctx, QUERY).await.unwrap();
    let e = get(&ctx, BALANCE).await.unwrap_err();
    assert!(e.message.contains("закрыт биржей"), "{}", e.message);
    assert_eq!(srv.of(BALANCE).len(), 1, "путь закрыт и после бана");
}
