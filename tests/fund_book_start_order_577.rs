//! Файл: tests/fund_book_start_order_577.rs
//! Что делает: сторож порядка старта ядра для решения 577 (бывш. 518 release-1216; перенос в линию 1218, FMEA
//! «порядок старта»): книга денег сделки грузится до учёта сделок (fund_book_flush::start → ledger::load), отметка
//! пережившим перезапуск сделкам — сразу после учёта (fund_book_restart::note_resumed), повторы возвратов —
//! только после книги (cash_return_retry::resume). Иначе повтор части возврата (В15) пошёл бы без книги.
//! Читает исходник src/core/engine.rs (как сторожа по исходникам core_lock_reentry_guard). Моков нет.
//!
//! Кто вызывает: cargo test. От чего зависит: src/core/engine.rs.

#[test]
fn fund_book_loads_before_deals_and_return_retries() {
    let path = format!("{}/src/core/engine.rs", env!("CARGO_MANIFEST_DIR"));
    let src = std::fs::read_to_string(&path).unwrap();
    let at = |what: &str| {
        let mut it = src.match_indices(what);
        let first = it.next().unwrap_or_else(|| panic!("в engine.rs нет вызова {what}")).0;
        assert!(it.next().is_none(), "в engine.rs больше одного вызова {what}");
        first
    };
    let book = at("super::fund_book_flush::start(&core)");
    let deals = at("super::ledger::load(&core)");
    let resumed = at("super::fund_book_restart::note_resumed(&core)");
    let retries = at("super::cash_return_retry::resume(&core)");
    assert!(book < deals, "книга денег сделки должна грузиться до сделок");
    assert!(deals < resumed, "отметка пережившим перезапуск — после загрузки сделок");
    assert!(book < retries, "повторы возвратов — только после загрузки книги");
}
