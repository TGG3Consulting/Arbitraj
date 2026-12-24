//! Файл: core/fund_book_alert.rs
//! Что делает: решение 577 — тревога fund.step_unknown: внутренний перевод или вывод с неизвестным исходом, поиск в
//! истории биржи не нашёл (или поиска у биржи нет). В Telegram — текст и кнопка «Проверить снова и продолжить»
//! (callback «fund_check:f.<ключ>» — кнопка записи «Ручного управления», notify/press_record.rs), на экране — та же
//! запись (fund_book_rows.rs). Тревога снова приходит после каждого нажатия без результата.
//! Кто вызывает: core/fund_book_flush.rs (start — задача run), core/fund_book_cmd.rs (raise).
//! От чего зависит: gateway/fund_book*.rs, notify/acts.rs, manual.rs (publish), fund_book_rows.rs (ключ записи).
//! Настройки: нет (событие fund.step_unknown включается в «Уведомлениях»).

use crate::gateway::fund_book::{self, Key, Step};
use crate::gateway::fund_book_queue as queue;
use crate::notify::acts::act;

use super::engine::Core;
use super::fund_book_rows as rows;

/// Задача тревог: ждёт ключи из очереди и шлёт тревогу по каждому, если он ещё «итог неизвестен». Ошибок нет.
pub async fn run(core: Core) {
    loop {
        queue::wait_alerts().await;
        for key in queue::take_alerts() {
            raise(&core, &key, "").await;
        }
    }
}

/// Тревога по ключу (если шаг — Unknown). Принимает: ядро, ключ, добавку к тексту («средства не найдены»). Ошибок нет.
pub async fn raise(core: &Core, key: &Key, extra: &str) {
    let Ok(Some(step @ Step::Unknown { .. })) = fund_book::step(key) else {
        return;
    };
    let (unsent, id) = (rows::unsent(key, &step), rows::record_key(key));
    let tail = if unsent {
        ""
    } else {
        ". POST перевода не повторяется. «Проверить снова и продолжить» — поиск в истории биржи с момента отправки до нажатия"
    };
    let text = format!(
        "Деньги сделки {} на {} ({}): {}{extra}{tail}",
        key.relay,
        crate::notify::human::venue(&key.venue),
        key.ticker,
        rows::words(key, &step)
    );
    let acts = vec![if unsent {
        act("Сверено: деньги на торговом", format!("fund_tr:{id}"))
    } else {
        act("Проверить снова и продолжить", format!("fund_check:{id}"))
    }];
    core.inner
        .deps
        .notify_acts("fund.step_unknown", Some(&key.venue), &text, acts)
        .await;
    super::manual::publish(core);
}
