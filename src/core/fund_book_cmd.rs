//! Файл: core/fund_book_cmd.rs
//! Что делает: решение 577 — кнопки записи «Деньги сделки — итог перевода неизвестен» (экран «Ручное управление» и
//! Telegram): «Проверить снова и продолжить» — поиск перевода в истории биржи (контракт transfer_lookup) в окне
//! [t0, момент нажатия]; найден — шаг подтверждён (успех: вся сумма; отказ: шаг снят) и процесс продолжается с шага
//! (часть возврата — «Перегнать», которая делает только вывод); не найден — «средства не найдены» и снова тревога с
//! той же кнопкой. «Сверено: …» — человек сам сверил на бирже (запись OnWithdrawAcc или снята). POST не повторяется.
//! Кто вызывает: core/commands.rs.
//! От чего зависит: gateway/fund_book*.rs, fund_lookup.rs, fund_book_alert.rs (raise), manual_cash.rs (UsdtRetry), cash_return_parts.rs (валюта части).
//! Настройки: нет.

use crate::core::types::{ManualAction, VenueId};
use crate::gateway::fund_book::{self, Key, Step};
use crate::gateway::fund_lookup::{Found, TransferQuery};
use crate::storage::journal::Level;

use super::engine::{Core, lk};

/// Команда кнопок книги. Принимает: ядро, действие, кто нажал. Возвращает: None — действие не отсюда; Some(итог).
pub async fn command(core: &Core, a: &ManualAction, who: &str) -> Option<Result<String, String>> {
    let r = match a {
        ManualAction::FundCheck { key } => check(core, key, who).await,
        ManualAction::FundReconciled { key, withdraw_acc } => reconcile(key, *withdraw_acc),
        _ => return None,
    };
    let line = format!("{} ({who}): {}", a.title(), r.as_ref().unwrap_or_else(|e| e));
    core.inner.deps.log(Level::Warn, "core.fund_book", None, line, None).await;
    super::manual::publish(core);
    Some(r)
}

/// Шаг Moving внутри Unknown. Ошибка — запись не «итог неизвестен» перевода.
fn moving(key: &Key) -> Result<crate::gateway::fund_book::Sent, String> {
    match fund_book::step(key)? {
        Some(Step::Unknown { last, .. }) => match *last {
            Step::Moving { sent, .. } => Ok(sent),
            other => Err(format!("последний шаг — {}: сверьте вручную", other.title())),
        },
        _ => Err("записи с неизвестным итогом нет — уже решено".into()),
    }
}

/// «Проверить снова и продолжить»: перевод — поиск в истории переводов, вывод — по точной метке в истории выводов
/// (fund_book_restart.rs). Ошибки: записи нет, поиск не удался, средства не найдены (тревога снова).
async fn check(core: &Core, id: &str, who: &str) -> Result<String, String> {
    let key = Key::parse(id).ok_or_else(|| format!("неверный ключ записи {id}"))?;
    let withdraw = matches!(fund_book::step(&key)?, Some(Step::Unknown { last, .. }) if matches!(*last, Step::Withdrawing { .. }));
    let r = if withdraw {
        super::fund_book_restart::settle_withdraw(core, &key).await
    } else {
        lookup_move(core, &key).await
    };
    match r {
        Ok(text) => Ok(format!("{text}{}", resume(core, &key, who).await)),
        Err(e) => {
            super::fund_book_alert::raise(core, &key, &format!(" — {e}")).await;
            Err(e)
        }
    }
}

/// Поиск перевода записи в истории биржи (контракт transfer_lookup) в окне [t0, сейчас]; найден — шаг подтверждён
/// (успех — вся сумма, отказ — шаг снят). Принимает: ядро, ключ. Возвращает: текст итога. Ошибки: записи нет, поиск
/// не выполнен, несколько подходящих, средства не найдены.
pub(super) async fn lookup_move(core: &Core, key: &Key) -> Result<String, String> {
    let sent = moving(key)?;
    let q = TransferQuery {
        ticker: key.ticker.clone(),
        from: sent.from.clone(),
        to: sent.to.clone(),
        amount: sent.asked,
        since_ms: sent.at,
        until_ms: chrono::Utc::now().timestamp_millis(),
        client_id: sent.client_id.clone(),
    };
    let gw = core.inner.deps.gw.get(&VenueId(key.venue.clone())).await.map_err(|e| e.message)?;
    let found = gw.transfer_lookup(&q).await.map_err(|e| format!("поиск не выполнен: {}", e.message))?;
    match &found {
        Found::Done { op_id } => {
            crate::gateway::fund_book_run::apply(key, &found)?;
            Ok(format!("перевод найден в истории биржи (операция {op_id}) — шаг подтверждён"))
        }
        Found::Failed => {
            crate::gateway::fund_book_run::apply(key, &found)?;
            Ok("в истории биржи — отказ: ничего не переведено, шаг снят".into())
        }
        Found::Many => Err("в истории несколько подходящих записей — не выбираем; сверьте вручную («Сверено: …»)".into()),
        Found::NotFound => Err("средства не найдены".into()),
    }
}

/// Продолжение с шага: часть возврата на этой площадке — «Перегнать» (только вывод: деньги на счёте вывода по книге).
/// Возвращает: добавку к итогу. Ошибок нет.
async fn resume(core: &Core, key: &Key, who: &str) -> String {
    if !matches!(fund_book::step(key), Ok(Some(Step::OnWithdrawAcc { .. }))) {
        return String::new();
    }
    // Решение 770: кнопка «Перегнать» ведёт часть этой площадки — она должна быть в валюте записи.
    let at = VenueId(key.venue.clone());
    // Частей на площадке бывает несколько: берётся часть в валюте записи (или без валюты), иначе — первая, и она отказывает.
    // У записи части с номером ищется ровно она (fund_book_core.rs part_key).
    let (deal, n) = super::fund_book_core::owner(&key.relay);
    let found = lk(&core.inner.deals).get(deal).and_then(|d| {
        let here: Vec<_> = super::cash_return_parts::all(d).into_iter().filter(|p| p.venue() == &at && (n.is_none() || p.spot().no == n)).collect();
        let own = here.iter().find(|p| !p.finished() && p.cur().is_none_or(|c| c == key.ticker));
        let p = own.or(here.first())?;
        Some((p.cur().map(str::to_string), p.spot().no))
    });
    let (cur, no) = found.unwrap_or_default();
    if let Some(cur) = cur.filter(|c| *c != key.ticker) {
        return format!("; возврат на {} — в {cur}, а запись — в {}: деньги не отправлены, нажмите «Перегнать» сами", key.venue, key.ticker);
    }
    let ids = match no {
        None => vec![format!("{deal}@{}", key.venue), deal.to_string()],
        Some(n) => vec![format!("{deal}@{}#{n}", key.venue)],
    };
    for deal_id in ids {
        // Решение 611: итог вывода выяснен книгой по бирже (деньги на счёте вывода) — второе подтверждение не нужно.
        let not_sent = super::manual_cash_credit::token_of(core, &deal_id);
        // Согласия на сумму меньше минимума депозита книга не даёт: о нём спросит сама кнопка (решение 770).
        let a = ManualAction::UsdtRetry { deal_id, not_sent, small: false };
        if let Some(r) = super::manual_cash::command(core, &a, who).await {
            return format!("; продолжение: {}", r.unwrap_or_else(|e| e));
        }
    }
    String::new()
}

/// «Сверено: …». Принимает: ключ, true — деньги на счёте вывода. Ошибки: ключ, записи нет, книга недоступна.
fn reconcile(id: &str, withdraw_acc: bool) -> Result<String, String> {
    let key = Key::parse(id).ok_or_else(|| format!("неверный ключ записи {id}"))?;
    let next = fund_book::set(&key, |cur| {
        let Some(Step::Unknown { last, .. }) = cur else {
            return None;
        };
        let amount = match last.as_ref() {
            Step::Moving { sent, .. } => sent.asked,
            other => other.owned(),
        };
        let at = chrono::Utc::now().timestamp_millis();
        Some(if withdraw_acc {
            Step::OnWithdrawAcc { amount, op_id: "сверено человеком".into(), at }
        } else {
            Step::Done
        })
    })?;
    next.map(|s| format!("запись {id}: {}", s.title()))
        .ok_or_else(|| "записи с неизвестным итогом нет — уже решено".into())
}
