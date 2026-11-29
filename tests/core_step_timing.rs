//! Файл: tests/core_step_timing.rs
//! Что делает: решение 265 — «Время по шагам»: (1) подбор объёма на записанных стакане BingX и пуле CAKE/USDT V2
//! (tests/size_common) под замером (core/step_timing.rs measure) даёт строку с этапом «подбор объёма», числом расчётов
//! объёма и средним на расчёт, частями «границы (бисекция)», «точки (изломы и сетка)», «расчёт объёма», «вне этапов»;
//! (2) HTTP-запрос общего обмена шлюза (gateway/http.rs exchange_full) под замером попадает в строку ордера по имени
//! «метод путь» с кодом ответа, а обмен без журнала (exchange — узел BSC, агрегатор) — нет. Тело ответа — записанный
//! ответ MEXC exchangeInfo (tests/data/mexc_2026-11-02/exchange_info.json), его отдаёт локальный сервер.
//! (3) Решение 265, включаемое: выключено (log.step_timing) — measure_if без замера, журнала запросов step_meter на
//! задаче нет, Steps не читает часы и строк не даёт; включено — есть. (4) Замер кандидата (решение 129) частей 265 не
//! содержит. Числа времени не проверяются — только названия шагов.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{step_timing, calc_timing, size_search}, arb::gateway::http, tests/size_common.

mod size_common;

use std::time::Duration;

use arb::core::calc_timing::stage;
use arb::core::size_memo::EVAL;
use arb::core::size_search::search;
use arb::core::size_search::{BOUNDS, POINTS, REFINE};
use arb::core::step_timing::{HEAD, Steps, measure, measure_if};
use arb::gateway::http::{Limits, exchange, exchange_full};
use arb::gateway::step_meter;
use rust_decimal::Decimal;
use size_common::curve::{Dir, RecCurve};
use size_common::{Rec, d, params};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn size_search_steps_are_named() {
    let rec = Rec::load("step-timing").await;
    let p = params(&rec, Dir::DexToBingx, d("20000"));
    let mut c = RecCurve {
        rec: &rec,
        dir: Dir::DexToBingx,
        slip: Decimal::ONE,
    };
    let (found, m) = measure(stage(|| "подбор объёма".into(), search(&mut c, &p))).await;
    let f = found.unwrap();
    let text = m.calc_text("пересчёт с финальной котировкой");
    println!("{text}");
    for name in [
        HEAD,
        "пересчёт с финальной котировкой, всего",
        "подбор объёма",
        "расчётов объёма",
        "мс на расчёт",
        "границы (бисекция)",
        "точки (изломы и сетка)",
        "расчёт объёма",
        "вне этапов",
        "HTTP-запросов к биржам нет",
        "запросов к узлу сети DEX и агрегатору нет",
    ] {
        assert!(text.contains(name), "нет «{name}»: {text}");
    }
    // Число расчётов объёма в строке — то же, что посчитал подбор (без повторов из памяти).
    assert!(
        text.contains(&format!("расчётов объёма {}", f.choice.evals)),
        "{text}"
    );
    if f.choice.peaks > 0 {
        assert!(text.contains("уточнение"), "{text}");
    }
}

/// Сервер: на каждое соединение — ответ 200 с записанным телом. Возвращает: адрес.
async fn serve(body: String) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let _ = s.read(&mut buf).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(body.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn order_requests_are_listed() {
    let body = std::fs::read_to_string("tests/data/mexc_2026-11-02/exchange_info.json").unwrap();
    let base = serve(body).await;
    let lim = Limits {
        head: Duration::from_secs(5),
        idle: Duration::from_secs(5),
        total: Duration::from_secs(10),
        max_bytes: 64 * 1024 * 1024,
    };
    let http = reqwest::Client::new();
    let url = format!("{base}/api/v3/exchangeInfo?symbol=CAKEUSDT&signature=secret");
    let ((), m) = measure(async {
        exchange_full(http.get(&url), lim).await.unwrap();
        // Обмен без журнала (узел BSC, агрегатор) — не в списке.
        exchange(http.post(format!("{base}/node")), lim)
            .await
            .unwrap();
    })
    .await;
    let text = m.reqs_text("ордер покупки mexc");
    println!("{text}");
    assert_eq!(m.reqs.len(), 1, "{text}");
    for name in [
        HEAD,
        "ордер покупки mexc",
        "GET /api/v3/exchangeInfo",
        "код 200",
        "с +",
    ] {
        assert!(text.contains(name), "нет «{name}»: {text}");
    }
    assert!(
        !text.contains("secret") && !text.contains("/node"),
        "{text}"
    );
    // Флаг выключен (log.step_timing): журнала запросов на задаче нет, замера нет, строк нет; обмен идёт как раньше.
    let (seen, off) = measure_if(false, async {
        exchange_full(http.get(&url), lim).await.unwrap();
        step_meter::active()
    })
    .await;
    assert!(!seen && off.is_none(), "выключено — журнала запросов нет");
    let (seen, on) = measure_if(true, async { step_meter::active() }).await;
    assert!(seen && on.is_some_and(|m| m.reqs.is_empty()));
    let mut s = Steps::new(false);
    assert!(s.at().is_none(), "выключено — часы не читаются");
    s.mark(Some(std::time::Instant::now()), || {
        "ордер покупки mexc".into()
    });
    s.add(|| ("шаг".into(), 1));
    assert!(
        s.text("исполнение до покупки").is_none(),
        "выключено — строки нет"
    );
    let mut s = Steps::new(true);
    s.mark(s.at(), || "ордер покупки mexc".into());
    let t = s.text("исполнение до покупки").unwrap();
    assert!(
        t.starts_with(HEAD) && t.contains("ордер покупки mexc"),
        "{t}"
    );
}

#[tokio::test]
async fn each_placement_has_its_own_client_start() {
    let base = serve("{}".into()).await;
    let client = reqwest::Client::new();
    let limits = Limits {
        head: Duration::from_secs(5),
        idle: Duration::from_secs(5),
        total: Duration::from_secs(10),
        max_bytes: 1024,
    };
    let mut bounds = Vec::new();
    let (_, measured) = measure(async {
        for path in ["order/test", "order", "order"] {
            let before = chrono::Utc::now();
            exchange_full(
                client.post(format!("{base}/api/v3/{path}?signature=hidden")),
                limits,
            )
            .await
            .unwrap();
            bounds.push((before, chrono::Utc::now()));
        }
        exchange_full(client.get(format!("{base}/api/v3/order")), limits)
            .await
            .unwrap();
    })
    .await;
    assert_eq!(measured.reqs.len(), 4);
    for ((request, (before, after)), path) in
        measured
            .reqs
            .iter()
            .zip(bounds)
            .zip(["order/test", "order", "order"])
    {
        assert_eq!(request.name, format!("POST /api/v3/{path}"));
        let (_, stamp) = request.outcome.split_once(", старт HTTP ").unwrap();
        let start = chrono::DateTime::parse_from_rfc3339(stamp)
            .unwrap()
            .to_utc();
        assert!(before <= start && start <= after);
    }
    assert!(!measured.reqs[3].outcome.contains("старт HTTP"));
    assert!(!measured.reqs_text("MEXC").contains("hidden"));
}

/// Замер «Кандидатов» (решение 129) — как до решения 265: обычный замер (Timing::new) частей подбора объёма решения
/// 265 (границы, точки, уточнение, расчёт объёма) не содержит.
#[tokio::test]
async fn candidate_timing_has_no_detail_parts() {
    use arb::core::calc_report::report;
    use arb::core::calc_timing::{Timing, scope};
    let rec = Rec::load("step-timing-129").await;
    let p = params(&rec, Dir::DexToBingx, d("20000"));
    let mut c = RecCurve {
        rec: &rec,
        dir: Dir::DexToBingx,
        slip: Decimal::ONE,
    };
    let t = Timing::new(std::time::Instant::now());
    let work = stage(|| "подбор объёма".into(), search(&mut c, &p));
    scope(t.clone(), work).await.unwrap();
    let r = report(&t);
    let names: Vec<&str> = r
        .stages
        .iter()
        .flat_map(|s| s.parts.iter().map(|p| p.name.as_str()))
        .collect();
    assert_eq!(r.stages.len(), 1, "этап «подбор объёма»");
    for n in [BOUNDS, POINTS, REFINE, EVAL] {
        assert!(
            !names.contains(&n),
            "часть 265 «{n}» в замере кандидата: {names:?}"
        );
    }
}
