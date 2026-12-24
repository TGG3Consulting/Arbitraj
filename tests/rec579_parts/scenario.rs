//! Файл: tests/rec579_parts/scenario.rs (модуль бинарника записи tests/rec579.rs)
//! Что делает: решение 579, этап 2 (проект рев.6, заметки судьи — nocex/design.md §9 Т1а, Т6; §11 «сценарий короткий»)
//! — шаги записи на адаптере площадки DEX без бирж (виды площадок — только эта DEX):
//! - Т1а: attach(cexless) → Площадка (П): голова Parts.heads опрашивает узел; ждём 10 кругов опроса (eth_blockNumber
//!   через прокси);
//! - Т6: служба вселенной (dex_universe; §11: одна фабрика V2 в сценарии) — до первых подключённых пулов (проверка раз в
//!   200 мс; сколько ждать — min_attached сценария), голова вселенной (её номер — со следующего круга ведущей), затем
//!   заёмщик и исполнитель кошелька «rec» (dex_borrower_quote, dex_executor_quote — в П берут вселенную; не StaleData:
//!   голова П свежая), dex_cycles и dex_convert_quote по каждому из converts сценария, служба гасится сразу; число
//!   подключённых к концу сверяется с MAX_POOLS (≤ 50) — в вывод; события канала ядра (WalletQueue).
//!
//! Каждый шаг — строка вывода «шаг: итог» (ошибка — код и текст); шаги не обрываются ошибкой предыдущего.
//! Кто вызывает: tests/rec579.rs.
//! От чего зависит: arb::venues::bsc_dex::BscDex, gateway (Venue), proxy.rs (счётчик кругов опроса).
//! Настройки: нет своих.

use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;
use serde_json::Value;
use tokio::sync::{Notify, mpsc};

use arb::core::types::{Asset, DexAccountId};
use arb::gateway::contract::Venue;
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use arb::venues::bsc_dex::BscDex;

use super::proxy::Rec;

/// Предел пулов вселенной записи (§11).
const MAX_POOLS: u64 = 50;
/// Кругов опроса головы (§11, Т1а).
const POLLS: u64 = 10;
/// Сколько ждать проверки налогов монеты обмена.
const TAXES: Duration = Duration::from_secs(150);

/// Что делает: строка итога шага. Ошибок нет.
fn show<T: std::fmt::Debug>(step: &str, r: &arb::gateway::errors::GatewayResult<T>) {
    match r {
        Ok(v) => println!(
            "{step}: Ok {}",
            format!("{v:?}").chars().take(1200).collect::<String>()
        ),
        Err(e) => println!("{step}: Err {:?} {}", e.code, e.message),
    }
}

/// Что делает: ждёт условие до `limit`, проверка раз в 200 мс. Возвращает: дождался ли. Ошибок нет.
async fn until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < limit {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

/// Что делает: монета из сценария convert (адрес и тикер). Паника — нет поля (это запись).
fn asset(c: &Value, addr: &str, ticker: &str) -> Asset {
    Asset {
        chain: None,
        ticker: c[ticker].as_str().expect(ticker).into(),
        contract: Some(c[addr].as_str().expect(addr).parse().expect("адрес")),
    }
}

/// Что делает: шаги Т1а и Т6 (см. шапку). Принимает: адаптер, прокси, сценарий, bsc.blocks_poll_ms сценария.
/// Ошибок нет: итоги — в вывод.
pub async fn run(v: Arc<BscDex>, rec: &Rec, scenario: &Value, poll_ms: u64) {
    let (tx, mut rx) = mpsc::channel::<MarketEvent>(4096);
    show("Т1а attach_place(cexless)", &v.attach_place(tx, true).await);
    // Срок Т1а — три интервала опроса сценария на круг (bsc.blocks_poll_ms): опрос не быстрее настройки.
    let limit = Duration::from_millis(poll_ms.saturating_mul(POLLS * 3));
    let polls = until(limit, || rec.count("eth_blockNumber") >= POLLS).await;
    println!(
        "Т1а: кругов опроса {} (нужно {POLLS}) — {}",
        rec.count("eth_blockNumber"),
        if polls { "да" } else { "нет" }
    );
    let kick = Arc::new(Notify::new());
    let vu = v.clone();
    let uni = tokio::spawn(async move { vu.dex_universe(kick).await });
    let need = scenario["min_attached"].as_u64().unwrap_or(1);
    let mut attached = 0;
    let state = v.clone();
    for _ in 0..3000 {
        let st = state.dex_universe_state().await.unwrap_or_default();
        attached = st["status"]["attached"].as_u64().unwrap_or(0);
        if attached >= need {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    println!("Т6 dex_universe: подключено пулов {attached} (предел {MAX_POOLS})");
    let t0 = Instant::now();
    let stale = |r: &arb::gateway::errors::GatewayResult<_>| {
        r.as_ref().is_err_and(|e| e.code == ErrorCode::StaleData)
    };
    let mut cycles = v.dex_cycles().await.map(|c| c.len());
    while stale(&cycles) && t0.elapsed() < limit {
        tokio::time::sleep(Duration::from_millis(500)).await;
        cycles = v.dex_cycles().await.map(|c| c.len());
    }
    println!("Т6 голова вселенной: ждали {} мс", t0.elapsed().as_millis());
    let b = v.for_account(&DexAccountId("rec".into()));
    if let Err(e) = &b {
        println!("Т6 for_account(rec): Err {:?} {}", e.code, e.message);
    }
    if let Ok(b) = &b {
        show("Т6 dex_borrower_quote", &b.dex_borrower_quote().await);
        show("Т6 dex_executor_quote", &b.dex_executor_quote().await);
    }
    show("Т6 dex_cycles", &cycles);
    for convert in scenario["converts"].as_array().into_iter().flatten() {
        let cur = asset(convert, "currency", "currency_ticker");
        let base = asset(convert, "base", "base_ticker");
        let qty = Decimal::from_str(convert["qty"].as_str().expect("qty")).expect("qty — число");
        // Налоги монет вселенной проверяются после отбора кругов, а пул, перечитываемый после обмена, котировке не годен:
        // ждём, не дольше TAXES.
        let wait = |c: ErrorCode| matches!(c, ErrorCode::CoinNotChecked | ErrorCode::NoRoute | ErrorCode::StaleData);
        let t0 = Instant::now();
        let mut q = v.dex_convert_quote(&cur, &base, qty).await;
        while q.as_ref().is_err_and(|e| wait(e.code)) && t0.elapsed() < TAXES {
            tokio::time::sleep(Duration::from_secs(1)).await;
            q = v.dex_convert_quote(&cur, &base, qty).await;
        }
        let step = format!("Т6 dex_convert_quote {} → {}", base.ticker, cur.ticker);
        println!("{step}: ждали налоги и пулы {} мс", t0.elapsed().as_millis());
        show(&step, &q);
    }
    let st = state.dex_universe_state().await.unwrap_or_default();
    let at_end = st["status"]["attached"].as_u64().unwrap_or(0);
    uni.abort();
    println!(
        "Т6: подключено пулов к концу шагов {at_end}; предел {MAX_POOLS} — {}",
        if at_end <= MAX_POOLS {
            "соблюдён"
        } else {
            "превышен"
        }
    );
    let mut queues = 0;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, MarketEvent::WalletQueue(_)) {
            queues += 1;
        }
    }
    println!("Т6 канал ядра: событий WalletQueue {queues}");
}
