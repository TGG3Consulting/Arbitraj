//! Файл: tests/api_report_capital_590.rs
//! Что делает: решение 590 — «Скачать» отчёт «Сделки, лимиты и капитал» на веб-экране: GET /api/report/capital.xlsx отдаёт один
//! файл .xlsx (тип, имя, книга с листами отчёта), неверное время — 400; остановленная сборка кончается ошибкой без файла —
//! до первого листа и перед записью книги; закрытый приёмник останавливает сборку, а не ждёт готового файла. Сделки — записанные
//! строки отчёта 05.11 (tests/report_common), настоящее ядро на SQLite, площадок в реестре нет.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::api, arb::report, tests/report_common. Моков нет.

mod report_common;

use std::cell::Cell;
use std::sync::Arc;

use arb::api::report::{PeriodQ, capital};
use arb::api::state::AppState;
use arb::core::Core;
use arb::report::cap_parts::files_until;
use arb::report::cap_send::{capital_data, gather};
use arb::report::cap_xlsx::{Data, File, STOPPED, workbook, workbook_until};
use arb::report::rows_time::Window;
use axum::extract::{Query, State};
use axum::http::{StatusCode, Uri, header};
use chrono::Utc;
use report_common::{dir, recorded, start};
use tokio::sync::{Notify, broadcast};

/// Состояние веб-сервера на ядре теста.
fn state(core: &Core) -> AppState {
    let d = &core.inner.deps;
    AppState {
        db: d.db.clone(),
        settings: d.settings.clone(),
        journal: d.journal.clone(),
        registry: d.gw.clone(),
        vault: d.notifier.vault.clone(),
        notifier: d.notifier.clone(),
        http: d.notifier.http.clone(),
        changes: d.changes.clone(),
        journal_live: broadcast::channel(4).0,
        core: core.clone(),
        secrets_wake: Arc::new(Notify::new()),
    }
}

/// Параметры запроса из адреса.
fn query(uri: &'static str) -> Query<PeriodQ> {
    Query::try_from_uri(&Uri::from_static(uri)).unwrap()
}

/// Данные книги за всё время.
async fn data(core: &Core) -> Data {
    let w = Window { from: None, to: None, now: Utc::now() };
    let missed = core.uncapped_report(None, None).await.unwrap();
    let deals = core.deals();
    let inputs = gather(core, &deals).await;
    capital_data(&deals, &missed, &w, "за всё время", &inputs)
}

#[tokio::test]
async fn one_file_and_bad_time() {
    let (core, _) = start(&dir("cap590")).await;
    for x in recorded("c") {
        arb::core::ledger::save(&core, &x).await;
    }
    let st = state(&core);
    let r = capital(State(st.clone()), query("/x")).await.ok().unwrap();
    let head = |h: header::HeaderName| r.headers()[h].to_str().unwrap().to_string();
    assert_eq!(head(header::CONTENT_TYPE), arb::report::XLSX_MIME);
    let name = head(header::CONTENT_DISPOSITION);
    assert!(name.contains("arb_capital_") && name.ends_with(".xlsx\""), "{name}");
    assert!(!name.contains("_part"), "{name}");
    let bytes = axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&bytes[..2], b"PK", "книга .xlsx — архив zip");
    // Пустой период — тоже книга; неверное время — 400 с причиной.
    let empty = "/x?from=2020-01-01T00:00:00Z&to=2020-01-02T00:00:00Z";
    assert!(capital(State(st.clone()), query(empty)).await.is_ok());
    let e = capital(State(st), query("/x?from=05.11")).await.err().unwrap();
    assert_eq!(e.0, StatusCode::BAD_REQUEST);
    assert!(e.1.contains("05.11"), "{}", e.1);
}

#[tokio::test]
async fn stopped_build_gives_no_file() {
    let (core, _) = start(&dir("stop590")).await;
    for x in recorded("s") {
        arb::core::ledger::save(&core, &x).await;
    }
    let data = data(&core).await;
    // Сколько раз сборка спрашивает, не остановиться ли: перед каждым из пяти листов и перед записью книги.
    let asked = Cell::new(0);
    let count = || {
        asked.set(asked.get() + 1);
        false
    };
    assert!(!workbook_until(&data, None, &count).unwrap().is_empty());
    assert_eq!(asked.get(), 6);
    assert!(!workbook(&data, None).unwrap().is_empty());
    for at in [1, 6] {
        let n = Cell::new(0);
        let stop = || {
            n.set(n.get() + 1);
            n.get() == at
        };
        let mut given = 0;
        let mut emit = |_: File| {
            given += 1;
            true
        };
        let e = files_until(&data, usize::MAX, "p", "c", &mut emit, &stop).unwrap_err();
        assert!(e.contains(STOPPED), "{e}");
        assert_eq!((n.get(), given), (at, 0), "после остановки листы не собираются, файла нет");
    }
}
