//! Файл: venues/bsc_dex/check/revert_data.rs
//! Что делает: одна общая функция «данные отката» ответа узла — для шага eth_simulateV1 (CallResult) и для любой
//! ошибки JSON-RPC с откатом (eth_call: поле error.data и текст error.message). Порядок источников:
//! 1. error.data (непустой hex) — так отдают откат op-geth (Base) и geth (Ethereum): записи узлов
//!    tests/data/first_run_dex_2026-11-26/elfomo_executor_base.json (`"returnData":"0x"`, `"message":"execution reverted"`,
//!    `"data":"0xaf610693"`) и fermi_ethereum.json (`"data":"0x08c379a0…"`); схема — execution-apis 16caee27
//!    src/schemas/execute.yaml (CallResult.error: code, message, data);
//! 2. hex в тексте error.message («execution reverted: 0x…») — так отдаёт узел BSC (запись
//!    tests/data/executor_v3_live_2026-11-17/calls.json, поля data нет);
//! 3. returnData шага (если он непустой).
//!
//! Пустое error.data («0x», запись tests/data/executor_v5_base_2026-11-26/simulation_rpc.json) — не данные: берётся
//! следующий источник. На BSC поля data нет — итог тот же, что был до этой функции (текст, затем returnData).
//! Решение 608: read — разбор отката, который раньше видел только returnData и текст (срок роутера, Permit2, «мало на
//! выходе»): прежние поля — первыми, затем данные из любого поля ответа. Где селектор уже читался, итог тот же.
//! Кто вызывает: check/{pass_judge, probe_calls}.rs, exec/{ur, ur_short, precheck_sim}.rs, quote/v2_pair_sim.rs. pick работает на сырых полях ответа без CallResult — её можно
//! звать и для отката eth_call (quote/quoter_revert.rs revert_data: error.data из raw и error.message).
//! От чего зависит: check/simulate.rs (CallResult).
//! Настройки: нет.

use alloy_primitives::Bytes;

use super::simulate::CallResult;

/// Что делает: выбирает данные отката по сырым полям ответа узла в порядке error.data → hex в message → returnData.
/// Принимает: error.data (None — поля нет), текст error.message, returnData (пусто — нет).
/// Возвращает: данные отката; None — ни в одном источнике данных нет.
/// Ошибки: нет (не hex в message — источник пропускается).
pub fn pick(data: Option<&[u8]>, message: &str, return_data: &[u8]) -> Option<Bytes> {
    if let Some(d) = data.filter(|d| !d.is_empty()) {
        return Some(Bytes::copy_from_slice(d));
    }
    if let Some(i) = message.find("0x")
        && let Ok(b) = alloy_primitives::hex::decode(message[i + 2..].trim())
    {
        return Some(Bytes::from(b));
    }
    (!return_data.is_empty()).then(|| Bytes::copy_from_slice(return_data))
}

/// Что делает: данные отката шага eth_simulateV1 (pick по полям итога вызова).
/// Принимает: итог вызова. Возвращает: данные отката; None — нет. Ошибки: нет.
pub fn of(r: &CallResult) -> Option<Bytes> {
    let (data, message) = match &r.error {
        Some(e) => (e.data.as_ref().map(|d| d.as_ref()), e.message.as_str()),
        None => (None, ""),
    };
    pick(data, message, &r.return_data)
}

/// Что делает: решение 608 — разбор отката шага `parse`(данные, текст узла): сначала returnData и текст, как раньше,
/// затем данные отката из любого поля (of). Принимает: итог вызова, разбор. Возвращает: первый ответ разбора; None —
/// откат другой. Ошибки: нет.
pub fn read<T>(r: &CallResult, parse: impl Fn(&[u8], &str) -> Option<T>) -> Option<T> {
    let text = r.error.as_ref().map_or("", |e| e.message.as_str());
    parse(&r.return_data, text).or_else(|| parse(&of(r).unwrap_or_default(), text))
}
