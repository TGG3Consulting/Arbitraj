//! Файл: gateway/urgency.rs
//! Что делает: срочность запросов к площадке (решение 61) — общий для ядра и адаптеров класс задачи. Ядро помечает
//! путь сделки (расчёт кандидата, предпроверка, исполнение) как Trade; адаптер ставит свои классы проверкам и фону.
//! Очередь узла BSC (venues/bsc_dex/node/pace.rs) отдаёт освободившееся место по классу: сначала Trade, потом Check,
//! потом Quote, потом Background — строгий порядок (подтверждено Тиграном, решение 61), с гарантированной долей фона
//! из настройки bsc.node_background_share_pct. Внутри класса — по приходу.
//!   Trade — путь сделки: расчёт кандидата и предпроверка ядра, обмен, вывод, сверки перевода, слежение за транзакцией.
//!   Check — проверки монет и крючков (пробный обмен налогов, пробы крючков, перепроверка).
//!   Quote — котировки живого экрана на каждый тик (ниже проб налогов).
//!   Background — всё остальное: загрузка и проверка пулов, цикл квотера, балансы.
//!   Verify — цикл сверки с квотером при заданной bsc.node_verify_share_pct (ниже фона, своя гарантированная доля;
//!   задача settle-base-verify, node/pace.rs verify_class).
//! Класс задаётся на задачу tokio (task_local): `scope(класс, работа)`; не задан — Background. Задача tokio класс не
//! наследует — его передают при запуске (`scope(current(), …)` или `inherit(…)`, решение 502).
//! Кто вызывает: core/candidates.rs, core/executor.rs (Trade); адаптер DEX (venues/bsc_dex: mod.rs, pools/market.rs,
//! exec/txs.rs, node/pace.rs).
//! Решение 615 (Н7): перечень классов, их число и имена — из одного списка (classes!): новый класс сам попадает в очередь
//! узла, снимок доски ожидания (gateway/wait_board.rs) и текст сторожа расчётов.
//! От чего зависит: tokio (task_local), cpu_budget.rs (carry).
//! Настройки: нет (доля фона — у очереди узла).

use std::future::Future;

/// Перечисление классов и всё, что считается по их списку: порядок, число, имена.
macro_rules! classes {
    ($($(#[$doc:meta])* $name:ident,)+) => {
        /// Класс срочности. Порядок объявления — порядок очереди (меньше — раньше).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Urgency {
            $($(#[$doc])* $name,)+
        }

        impl Urgency {
            /// Имена классов по порядку очереди.
            pub const NAMES: &'static [&'static str] = &[$(stringify!($name)),+];
            /// Сколько классов.
            pub const COUNT: usize = Self::NAMES.len();
            /// Все классы по порядку очереди.
            pub const ALL: [Urgency; Self::COUNT] = [$(Urgency::$name),+];

            /// Номер класса в массивах учёта (порядок ALL). Ошибок нет.
            pub const fn idx(self) -> usize {
                self as usize
            }
        }
    };
}

classes! {
    /// Путь сделки.
    Trade,
    /// Проверки монет и крючков.
    Check,
    /// Котировки живого экрана.
    Quote,
    /// Фон: пулы, квотер-цикл, прочее.
    Background,
    /// Задача settle-base-verify: цикл сверки с квотером, когда задана своя доля bsc.node_verify_share_pct — ниже
    /// всего фона (в том числе чтений сессий пачек), с гарантированной долей мест (node/queue.rs). Доля не задана —
    /// класс не ставится, цикл сверки идёт Background, как раньше.
    Verify,
}

tokio::task_local! {
    static CLASS: Urgency;
}

/// Класс текущей задачи. Не задан — Background. Ошибок нет.
pub fn current() -> Urgency {
    is_set().unwrap_or(Urgency::Background)
}

/// Класс текущей задачи, если его задали. Ошибок нет.
pub fn is_set() -> Option<Urgency> {
    CLASS.try_with(|c| *c).ok()
}

/// Выполняет работу с классом `class`. Принимает: класс, работу. Возвращает: её результат. Ошибок нет.
pub async fn scope<F: Future>(class: Urgency, work: F) -> F::Output {
    CLASS.scope(class, work).await
}

/// Решение 502 (инцидент KOR 06.12.2026): работа для `tokio::spawn` с классом ТЕКУЩЕЙ задачи — задача tokio класс не
/// наследует, без переноса дочерняя задача сделки идёт Background (approve заранее держал замок nonce кошелька, а
/// продажа Trade ждала). Звать в задаче-родителе, до spawn: класс читается сразу. Принимает: работу. Возвращает:
/// будущее с классом родителя (не задан у родителя — без класса, то есть Background). Решение 618: и с ярусом счёта
/// процессора родителя (cpu_budget.rs carry). Ошибок нет.
pub fn inherit<F: Future>(work: F) -> impl Future<Output = F::Output> {
    super::cpu_budget::carry(scope_opt(is_set(), work))
}

/// Как `scope`, но класс может быть не задан — тогда работа идёт без него (решение 129: перенос класса в поток счёта
/// котировки DEX, venues/bsc_dex/quote/cpu.rs). Ошибок нет.
pub async fn scope_opt<F: Future>(class: Option<Urgency>, work: F) -> F::Output {
    match class {
        Some(c) => CLASS.scope(c, work).await,
        None => work.await,
    }
}
