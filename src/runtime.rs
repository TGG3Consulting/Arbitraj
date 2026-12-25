//! Файл: runtime.rs
//! Что делает: среда tokio бота — всё, кроме службы вселенной пулов (venues/bsc_dex/uni_runtime.rs, продаж там нет). То же, что
//! #[tokio::main] (https://docs.rs/tokio-macros/latest/tokio_macros/attr.main.html), но стек потока — WORKER_STACK, а не 2 МиБ.
//! Кто вызывает: main.rs. От чего зависит: tokio. Настройки: нет — размер нужен до чтения базы.

use std::future::Future;

/// Стек потока среды (решение 671): переполнение роняет процесс со всеми сделками. Умолчание tokio — 2 МиБ. Замер 25.12: ядро до входа в
/// адаптер — до 503 КиБ, обмен своим сборщиком под ним — до 943, через подписанную котировку — ещё 295: вместе до 1,7 МиБ (верхняя оценка).
/// Это только адресное пространство: память занимает лишь то, до чего стек дошёл. Размер — и у потоков spawn_blocking.
pub const WORKER_STACK: usize = 4 * 1024 * 1024;

/// Выполняет работу в новой среде до конца. Паника: система не дала создать потоки (как у #[tokio::main]).
pub fn run<F: Future>(work: F) -> F::Output {
    let mut rt = tokio::runtime::Builder::new_multi_thread();
    let rt = rt.enable_all().thread_stack_size(WORKER_STACK).build().expect("среда tokio не создана");
    rt.block_on(work)
}
