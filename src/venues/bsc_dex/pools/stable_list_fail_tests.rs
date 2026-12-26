//! Файл: venues/bsc_dex/pools/stable_list_fail_tests.rs
//! Что проверяет: Extra::fail (решение 687) — повтор всего поиска по фабрикам (no_answer) заводят только сбой узла и сдвиг
//! данных; постоянная причина (код другой, форма ответа, нет настройки) — заметка без повтора.
//! Кто вызывает: cargo test (модуль stable_list.rs).
//! От чего зависит: stable_list.rs, gateway/errors.rs.

use super::Extra;
use crate::gateway::errors::{ErrorCode, GatewayError};

#[test]
fn only_node_failures_repeat_the_scan() {
    let mut x = Extra::default();
    for code in [ErrorCode::NotApplicable, ErrorCode::BadResponse, ErrorCode::NotConfigured] {
        x.fail(Some("dagrow"), GatewayError::new(code, None, "код фабрики другой"));
    }
    assert_eq!((x.no_answer, x.notes.len()), (0, 3), "постоянная причина — только заметка");
    assert_eq!(x.notes[0], "dagrow: код фабрики другой");
    for code in [ErrorCode::Unreachable, ErrorCode::StaleData] {
        x.fail(None, GatewayError::new(code, None, "узел молчит"));
    }
    assert_eq!((x.no_answer, x.notes.len()), (2, 5), "сбой узла — повтор");
    assert_eq!(x.notes[4], "узел молчит");
}
