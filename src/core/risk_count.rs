//! Файл: core/risk_count.rs
//! Что делает: решение 177 (Тигран, 05.11.2026) — что считается «ошибкой площадки подряд» (risk.max_errors_in_row,
//! risk.rs on_error) и кто её считает.
//! 1. Отказ ДО отправки транзакции или ордера (своя проверка или отказ площадки, деньги и газ не тронуты: расхождение с
//!    квотером и цена хуже допустимой — QuoteMismatch, нет маршрута, данные устарели, налоги не проверены, проверка пула
//!    не прошла, настройка не задана, секреты закрыты, не хватает средств, ордер отклонён (правила ордера — свои или
//!    площадки, решение 134), откат ПРОБЫ свопа — SwapReverted без факта транзакции) — не считается ни у автоматики,
//!    ни у человека. Факт транзакции в сети (GatewayError.tx) — считается всегда.
//! 2. Ручные команды человека («Продать сейчас», «Продать и перегнать» — у алерта и остановленной сделки, «Продать» в
//!    «Балансах», «Перегнать», «Перевести USDT») не считаются совсем: сбой пишется в журнал и уведомление, а паузу
//!    площадки по ошибкам ставит только автоматика. Признак «ручное» — на задаче (tokio task_local): его ставят
//!    core/commands.rs (вся команда) и места, где команда запускает свою отдельную задачу (manual.rs, manual_halted.rs,
//!    manual_cash.rs). Продажа остатка через режим застрявшей монеты после частичной ручной продажи — снова автоматика
//!    (sell.rs, auto). Перегон выручки после «Продать и перегнать» — общий шаг закрытия (своя задача) — автоматика.
//!
//! 3. Решение 225: отказ вывода, неверный адрес, вывод заблокирован (WithdrawRejected, InvalidAddress, WithdrawLocked;
//!    auto_pause::no_pause) — паузу не ставят вовсе, поэтому и ошибкой подряд не считаются (вывод не создан, деньги не
//!    тронуты; вывод не повторяем, продаём на месте — решение 220б).
//!
//! 4. Решение 671: бот сам повторяет продажу после отката в блоке, поэтому доказанные откаты продажи одной сделки — одна ошибка, а не
//!    одна за каждую попытку (counted): иначе одна монета поставила бы на паузу всю площадку. Откаты других сделок и прочие ошибки —
//!    как раньше.
//!
//! Живой случай 05.11 (сделка 20261105131254836GAIB): нажатия «Продать и перегнать» при отказе по квотеру растили
//! счётчик ошибок bsc_dex (3 → 6 → 9) и ставили на паузу ВСЮ площадку DEX.
//! Кто вызывает: core/rules_apply.rs (counted, is_manual), core/commands.rs, manual.rs, manual_halted.rs, manual_cash.rs,
//! sell.rs (manual, auto), sell_next.rs (auto), sell_loop.rs (snapshot, restore — решение 389).
//! От чего зависит: gateway/errors.rs.
//! Настройки: нет.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::gateway::errors::{ErrorCode, GatewayError};

tokio::task_local! {
    /// true — задача выполняет ручную команду человека.
    static MANUAL: bool;
}

/// Считается ли ошибка в «ошибки площадки подряд» (без учёта ручного признака). Принимает: ошибку шлюза.
/// Возвращает: false — отказ до отправки (см. шапку, п. 1). Ошибок нет.
pub fn counts(e: &GatewayError) -> bool {
    // Решение 497 (Q6, меняет решение 177): транзакция не вошла (исход известен — отмена вошла или nonce не занят:
    // монета на месте) или исход неизвестен (своя пауза кошелька/площадки уже стоит) — не «ошибка подряд».
    // Решение 671: закрытая продажа возвращена человеку, а её nonce заняла другая транзакция, — тоже «не вошла».
    let not_in = e.code == ErrorCode::QueueHalted && !e.is_reverted();
    if not_in || matches!(e.code, ErrorCode::TxNotIncluded | ErrorCode::OutcomeUnknown) {
        return false;
    }
    if e.tx.is_some() {
        return true;
    }
    !matches!(
        e.code,
        ErrorCode::QuoteMismatch
            | ErrorCode::NoRoute
            | ErrorCode::StaleData
            | ErrorCode::CoinNotChecked
            | ErrorCode::CoinCheckFailed
            | ErrorCode::NotConfigured
            | ErrorCode::SecretsLocked
            | ErrorCode::InsufficientBalance
            | ErrorCode::OrderRejected
            // Решение 268: цена лимитного ордера вне диапазона биржи — ордер не принят, деньги не тронуты (как OrderRejected).
            | ErrorCode::PriceOutOfRange
            // Решение 182: ордер биржи снят без исполнения (IOC/FOK) — деньги не тронуты, это движение рынка.
            | ErrorCode::OrderNotFilled
            | ErrorCode::NotApplicable
            | ErrorCode::SwapReverted
            // Решение 225 (п. 3 шапки): паузы по ним нет вовсе.
            | ErrorCode::WithdrawRejected
            | ErrorCode::InvalidAddress
            | ErrorCode::WithdrawLocked
            // Решение 253, дополнение t82: проблема аккаунта — как InvalidAddress.
            | ErrorCode::AccountRestricted
            // Дополнение t85: лимит вывода аккаунта — своя пауза (withdraw_limit_pause.rs), не ошибка подряд.
            | ErrorCode::WithdrawLimit
            // Решение 231 (дополнение): очередь кошелька остановлена — транзакция не подписывалась (отказ до отправки).
            | ErrorCode::QueueHalted
    )
}

/// Как counts, но доказанный откат продажи `sale` (id сделки; None — не продажа) считается один раз на сделку (шапка, п. 4). Ошибок нет.
pub fn counted(e: &GatewayError, sale: Option<&str>) -> bool {
    counts(e) && !sale.is_some_and(|deal| e.is_reverted() && again(deal))
}

/// Был ли уже откат продажи этой сделки. Память процесса: после перезапуска цепочки повторов нет.
fn again(deal: &str) -> bool {
    static SEEN: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);
    let mut m = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    m.retain(|_, at| at.elapsed() < Duration::from_secs(86_400));
    m.insert(deal.into(), Instant::now()).is_some()
}

/// Выполняет работу как ручную команду человека (п. 2 шапки). Принимает: работу. Возвращает: её итог. Ошибок нет.
pub async fn manual<F: Future>(f: F) -> F::Output {
    MANUAL.scope(true, f).await
}

/// Выполняет работу как автоматику внутри ручной команды (остаток после частичной продажи — режим застрявшей монеты).
/// Принимает: работу. Возвращает: её итог. Ошибок нет.
pub async fn auto<F: Future>(f: F) -> F::Output {
    MANUAL.scope(false, f).await
}

/// Решение 389 (core/sell_loop.rs): признак «ручное», видимый сейчас в задаче. None — не поставлен. Ошибок нет.
pub fn snapshot() -> Option<bool> {
    MANUAL.try_with(|m| *m).ok()
}

/// Решение 389: выполняет работу с признаком снимка (поставлен — то же значение; нет — не трогается). Принимает:
/// снимок, работу. Возвращает: её итог. Ошибок нет.
pub async fn restore<F: Future>(s: Option<bool>, f: F) -> F::Output {
    match s {
        Some(m) => MANUAL.scope(m, f).await,
        None => f.await,
    }
}

/// Идёт ли сейчас ручная команда человека. Вне признака (автоматика, другая задача) — false. Ошибок нет.
pub fn is_manual() -> bool {
    MANUAL.try_with(|m| *m).unwrap_or(false)
}
