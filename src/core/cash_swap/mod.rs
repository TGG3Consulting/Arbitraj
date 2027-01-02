//! Папка: core/cash_swap
//! Что делает: решение 770, проект 6.3–6.7 — обмен одной валюты возврата на другую ордером биржи или кошельком DEX (USDC ↔ USDT): до вывода, после прихода или на месте. Состояние —
//! часть возврата сделки (cash_return_state/change.rs Change). Обычные ордера, выводы и бот без списка валют этой папки не касаются.
//! - run.rs — задача одного обмена: что сейчас записано, то и делает; одна на часть; поднимается после перезапуска;
//! - send.rs — ордер: деньги, стакан, объём, запись ID в базу, отправка, разбор отказа;
//! - resolve.rs — ответ потерян: поиск ордера, после перезапуска — доказательство «ордера не было»;
//! - wallet.rs — то же кошельком сделки на DEX: разрешение, транзакция, исход; ждёт, пока кошелёк не нужен сделкам;
//! - hand.rs — кнопки обмена, чей исход не узнан: «Обмена не было — обменять»; proof.rs — проверка, что прежнего ордера не было; again.rs — поиск прежних ордеров после такого ответа;
//! - settle.rs — итог: отдано, получено, комиссии, затраты; конец обмена;
//! - qty.rs — объём и цена по стакану; visible.rs — сколько денег сделки видно на счёте; wake.rs — события, которые будят ждущий обмен.
//!
//! Живой процесс сам нового ордера вместо потерянного не ставит никогда — только ищет; ставит после нажатия человека и своей проверки (hand.rs). Повтор после отказа запускает событие, а не таймер; предела попыток нет.
//! Кто вызывает: core/ledger_load.rs (resume), cash_return_job.rs (start — закрытие, pause); события — tick.rs, rebuild.rs, engine.rs,
//! credit_event.rs, free_cash.rs, ledger_now.rs. От чего зависит: gateway/contract.rs (prepare_order, trade, find_order, resolve_trade, order_proof, swap_account).
//! Настройки: risk.outcome_poll_s, risk.outcome_max_s, venue.order_poll_ms, venue.rate_limit_pause_ms, venue.book_stale_ms (по бирже).

mod again;
mod hand;
mod proof;
mod qty;
mod resolve;
mod run;
mod send;
mod settle;
mod visible;
pub mod wake;
mod wallet;

pub(super) use hand::{command, records};
pub(super) use run::{pause, poll};
pub use run::{resume, start};
