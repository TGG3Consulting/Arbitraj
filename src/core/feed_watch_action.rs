//! Файл: core/feed_watch_action.rs
//! Что делает: решения 202 и 213 — действия сторожа пар, которые выдаёт чистая логика (feed_watch_logic.rs,
//! feed_watch_conn.rs, feed_confirm.rs) и выполняет core/feed_watch.rs (команды адаптеру, журнал, Telegram).
//! Кто вызывает: feed_watch_logic.rs (pub use), feed_watch_conn.rs, feed_confirm.rs, feed_watch_act.rs, тесты.
//! Пара — монета с тикером площадки и валюта (решение 770).
//! От чего зависит: core/types (Pair), feed_rest_ref.rs (RestBook).
//! Настройки: нет.

use crate::core::types::Pair;

/// Что сделать.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Переподписать пару: попытка в круге (с 1) и номер круга (с 1).
    Resub {
        conn: String,
        pair: Pair,
        attempt: u32,
        round: u32,
    },
    /// Пара ожила после попыток.
    Recovered { conn: String, pair: Pair },
    /// Переподключить соединение: мёртвых пар из всех.
    Reconnect {
        conn: String,
        dead: usize,
        total: usize,
    },
    /// Переподключить нельзя — по паре соединения идёт сделка (id сделок).
    Blocked {
        conn: String,
        dead: usize,
        total: usize,
        deals: Vec<String>,
    },
    /// Предел переподключений за час исчерпан — нужен человек.
    GiveUp {
        conn: String,
        dead: usize,
        total: usize,
        count: usize,
    },
    /// Решение 213: спросить у биржи версию стакана пары (book_version), ответ — feed_confirm::apply.
    Check { conn: String, pair: Pair },
    /// Решение 213: книга не менялась с последнего кадра — стакан свежий до until_ms (book_confirmed); log — сказать
    /// в журнал (состояние пары сменилось).
    Confirmed {
        conn: String,
        pair: Pair,
        until_ms: i64,
        log: bool,
    },
    /// Решение 213: книга менялась до (пере)подписки и с тех пор не менялась — переподписка не поможет, стакана этой
    /// версии нет; log — состояние пары сменилось (дополнение 10.11: действие — на каждый ответ, журнал — по log и
    /// venue.feed_watch_log_ms, feed_watch_log.rs). t79: book — уровни ответа REST, по которому так решено (только у
    /// бирж по содержимому), — ставятся стаканом пары (feed_rest_book.rs); None — стакана этой версии нет.
    Unchanged {
        conn: String,
        pair: Pair,
        book: Option<super::feed_rest_ref::RestBook>,
        log: bool,
    },
    /// Решение 213: на бирже книга новее последнего кадра — кадры потеряны; log — как у Unchanged.
    Lost {
        conn: String,
        pair: Pair,
        why: String,
        log: bool,
    },
    /// Решение 367 (повторное ревью t163, Б1): биржа сказала «книга новее» впервые у нужной пары (повторная сверка без
    /// переподписки) — снять подтверждение тихой пары у адаптера (book_unconfirmed) и в состоянии рынка ядра
    /// (set_quiet 0). Без журнала (сводка считает «книга новее впервые»).
    Unconfirm { conn: String, pair: Pair },
    /// Решение 213: подтвердить не удалось (ошибка REST или нет сравнимой версии); log — причина сменилась.
    CheckFailed {
        conn: String,
        pair: Pair,
        why: String,
        log: bool,
    },
    /// Решение 213: пары молчат, подтвердить нельзя (why), кадры не по расписанию — только журнал, по паре один раз.
    QuietNoConfirm {
        conn: String,
        why: String,
        pairs: Vec<Pair>,
    },
}
