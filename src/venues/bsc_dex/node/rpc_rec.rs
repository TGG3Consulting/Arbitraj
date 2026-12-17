//! Файл: venues/bsc_dex/node/rpc_rec.rs
//! Что делает: запись запросов и ответов узла по HTTP в сырой журнал (этап 2 полного цикла, решение владельца
//! 03.12.2026) — данные для будущего офлайн-прогона: по строке (метод, параметры с блоком, ответ) восстанавливается
//! ответ на тот же запрос. Пишется в <data-dir>/raw/<площадка>/ (bsc_dex, base_dex, …) тем же потоком, что WS-события
//! пулов (storage/raw_log.rs write_node; формат — там). Ответ передаётся владением, после разбора вызывающим — без копии
//! тела; постановка без ожидания. Очередь полна — запись теряется, счётчик потерь площадки и вида «node_rpc» растёт;
//! на 1-й, 2-й, 4-й… потере — запись в журнал отдельной задачей (путь запроса не ждёт базу).
//! Записываются только ответы HTTP 2xx (в том числе ответ-ошибка JSON-RPC); ответы с HTTP-ошибкой, обрыв, превышение
//! предела — нет (тела нет или оно не дочитано).
//! Кто вызывает: node/rpc.rs (call_raw, call_unpaced, batch), node/rpc_capped.rs (call, batch), node/rpc_race.rs
//! (first_accepted_from — квитанции блока, гонка узлов).
//! От чего зависит: ctx.rs (raw, flag, log), storage/raw_log.rs.
//! Настройки: raw.node_rpc (по площадке; не задана или «нет» — не пишется), raw.queue_max, raw.rotate_s,
//! raw.zstd_level (общие, raw_log.rs).

use std::borrow::Cow;

use serde_json::{Value, json};

use crate::storage::journal::Level;

use super::super::ctx::Ctx;

/// Пишутся ли ответы узла этой площадки (raw.node_rpc = да). Ошибок нет: не задана — нет.
/// Решение 570 (Н14): окружение служб вселенной DEX ↔ DEX (Ctx.service) не пишет — миллионы ответов волн не вытесняют
/// записи рынка из очереди сырого журнала.
pub fn on(ctx: &Ctx) -> bool {
    ctx.service.is_none() && matches!(ctx.flag("raw.node_rpc"), Ok(true))
}

/// Ставит запрос и ответ узла в сырой журнал, если raw.node_rpc = да. Без ожидания.
/// Принимает: окружение, узел/канал (без адреса и ключа: «http», хост узла), тело запроса (своё — без копии; чужое
/// копируется только при включённой записи — запросы малы), ответ узла (владением). Ошибок нет.
pub fn rec(ctx: &Ctx, conn: &str, req: Cow<'_, Value>, resp: String) {
    if !on(ctx) {
        return;
    }
    let Some(n) = ctx
        .raw
        .write_node(ctx.place.id, conn, req.into_owned(), resp)
    else {
        return;
    };
    if n.is_power_of_two() {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            ctx.log(
                Level::Warn,
                "raw.lost",
                format!("Сырой журнал: очередь полна, потеряно ответов узла: {n} (raw.queue_max)"),
                Some(json!({ "kind": crate::storage::raw_log::KIND_NODE, "lost": n })),
            )
            .await;
        });
    }
}
