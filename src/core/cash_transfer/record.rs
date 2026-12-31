//! Файл: core/cash_transfer/record.rs
//! Что делает: решение 611 — запись о переводе USDT вне сделки (ручной перевод и режим «отдельно») в файле учёта:
//! - до перевода запись «идёт» подтверждена базой; база не приняла — перевода нет;
//! - зачислен или точно не ушёл — запись снята; исход неизвестен, перезапуск или обрыв задачи — запись остаётся;
//! - есть ID вывода или хеш — зачисление ищет бот (решение 613, find.rs) и снимает запись сам;
//! - пока запись есть, «отдельно» этому получателю не шлёт ни с кого, ручной перевод той же пары (откуда → куда) — отказ с
//!   причиной, с другой площадки — можно; снимает человек кнопкой «Проверено, снять» (экран «Ручное управление» и Telegram — одна запись).
//!
//! Переводы сделок сюда не пишутся: у них своя запись (Deal.usdt_return).
//! Кто вызывает: cash_transfer.rs (run, command), cash_return.rs (separate), ledger_load.rs (load), row.rs.
//! От чего зависит: row.rs, clue.rs, persist.rs, cash_return/failed.rs, cash_return_state/doubt.rs, engine.rs. Настроек нет.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::cash_return_state::{CHECK, doubt};
use crate::core::deal_return_cost::Relayed;
use crate::core::engine::{Core, lk};
use crate::core::op_error::OpError;
use crate::core::persist;
use crate::core::types::{DexAccountId, VenueId};
use crate::storage::journal::Level;

use super::row::{message, venue};

/// Вид записи в core_state.
pub const KIND: &str = "usdt_open";

/// Перевод USDT вне сделки, исход которого ещё не известен.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Open {
    pub id: String,
    /// Концы: «биржа» или «dex/кошелёк» (cash_transfer_check.rs End::key).
    pub from: String,
    pub to: String,
    pub amount: Decimal,
    pub unit: String,
    pub at: DateTime<Utc>,
    /// Почему ждёт человека; None — перевод идёт.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// Решение 613: по чему бот сам ищет зачисление (clue.rs).
    #[serde(default)]
    pub clue: super::clue::Clue,
}

impl Open {
    /// Начатый перевод. Принимает: ID, концы (откуда, куда), сумму, монету.
    pub fn new(id: &str, (from, to): (String, String), amount: Decimal, unit: String) -> Self {
        Open { id: id.into(), from, to, amount, unit, at: Utc::now(), check: None, clue: Default::default() }
    }
}

/// Записи по ID.
pub type Book = HashMap<String, Open>;

/// Есть ли незакрытый перевод этому получателю (держатель: биржа или кошелёк DEX): деньги могут быть в пути. Ошибок нет.
pub fn incoming(core: &Core, to: &str) -> bool {
    lk(&core.inner.usdt_moves.open).values().any(|x| x.to == to)
}

/// Почему перевод под записью не дал итога.
#[derive(Debug, Clone)]
pub enum Refusal {
    /// Перевод не начат: прошлый перевод той же пары не закрыт. check — почему ждёт человека; None — ещё идёт.
    Busy { id: String, check: Option<String> },
    /// Ошибка записи в базу (перевод не начат) или самого перевода.
    Failed(OpError),
}

impl Refusal {
    /// Ответ человеку: причина и что делать. Принимает: откуда, куда. Ошибок нет.
    pub fn words(&self, from: &VenueId, to: &VenueId) -> String {
        match self {
            Self::Busy { id, check: None } => {
                format!("прошлый перевод {id} той же пары ещё идёт — дождитесь его итога")
            }
            Self::Busy { id, check: Some(why) } => format!(
                "прошлый перевод {id} той же пары не закрыт: {why}. Проверьте и нажмите «Проверено, снять» на экране «Ручное управление»"
            ),
            Self::Failed(e) => format!("{e}. {}", crate::core::cash_return::failed::todo(from, to, e)),
        }
    }
}

/// Перевод под записью (см. шапку). Принимает: ядро, запись, счёт DEX, сам перевод (в куче). Возвращает: его итог. Ошибки:
/// та же пара ещё не закрыта, база не приняла запись (перевода нет), ошибка перевода.
pub async fn guarded(
    core: &Core,
    x: Open,
    acc: Option<&DexAccountId>,
    job: impl Future<Output = Result<Relayed, OpError>>,
) -> Result<Relayed, Refusal> {
    let (id, from, to, amount) = (x.id.clone(), venue(&x.from), venue(&x.to), x.amount);
    {
        let mut book = lk(&core.inner.usdt_moves.open);
        if let Some(old) = book.values().find(|o| o.from == x.from && o.to == x.to) {
            return Err(Refusal::Busy { id: old.id.clone(), check: old.check.clone() });
        }
        book.insert(id.clone(), x.clone());
    }
    let mut guard = Guard { core: core.clone(), id: id.clone(), done: false };
    if let Err(e) = persist::save(&core.inner.deps.db, KIND, &id, &x).await {
        guard.done = true;
        lk(&core.inner.usdt_moves.open).remove(&id);
        let e = OpError::from(format!("база не приняла запись перевода: {e} — перевод не начат"));
        crate::core::cash_return::failed::tell(core, &id, (&from, &to), acc, (amount, false, None), &e).await;
        return Err(Refusal::Failed(e));
    }
    let r = job.await;
    guard.done = true;
    match &r {
        Err(e) if doubt::maybe(e) => stuck(core, &id, &format!("исход неизвестен ({e}) — {CHECK}")).await,
        _ => clear(core, &id).await,
    }
    r.map_err(Refusal::Failed)
}

/// Задача перевода оборвалась: запись остаётся и ждёт человека.
struct Guard {
    core: Core,
    id: String,
    done: bool,
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if let Some(x) = lk(&self.core.inner.usdt_moves.open).get_mut(&self.id) {
            x.check = Some(format!("задача перевода оборвалась до итога — {CHECK}"));
        }
        crate::core::manual::publish(&self.core);
    }
}

/// Запись ждёт человека. Сбой базы — журнал (в базе осталась запись «идёт»: после перезапуска — то же). Ошибок нет.
pub(super) async fn stuck(core: &Core, id: &str, why: &str) {
    let x = {
        let mut book = lk(&core.inner.usdt_moves.open);
        let Some(x) = book.get_mut(id) else { return };
        x.check = Some(why.to_string());
        x.clone()
    };
    logged(core, id, persist::save(&core.inner.deps.db, KIND, id, &x).await).await;
    crate::core::manual::publish(core);
}

/// Запись снята. Сбой базы — журнал: после перезапуска бот попросит проверить. Ошибок нет.
pub(super) async fn clear(core: &Core, id: &str) {
    lk(&core.inner.usdt_moves.open).remove(id);
    logged(core, id, persist::remove(&core.inner.deps.db, KIND, id).await).await;
    crate::core::manual::publish(core);
}

async fn logged(core: &Core, id: &str, r: Result<(), crate::storage::db::DbError>) {
    if let Err(e) = r {
        let text = format!("Запись перевода USDT {id} не обновлена: {e}");
        core.inner.deps.log(Level::Error, "core.usdt_transfer", None, text, None).await;
    }
}

/// При запуске: переводы, чей итог не записан, — «проверьте», извещение; новые переводы этих пар ждут. Ошибок нет.
pub async fn load(core: &Core) {
    let deps = &core.inner.deps;
    let rows = match persist::load::<Open>(&deps.db, KIND).await {
        Ok(v) => v,
        Err(e) => {
            let text = format!("Записи переводов USDT не прочитаны: {e}");
            return deps.log(Level::Error, "core.usdt_transfer", None, text, None).await;
        }
    };
    for mut x in rows {
        let new = x.check.is_none();
        let why = x.check.get_or_insert_with(|| format!("перезапуск посреди перевода — {CHECK}")).clone();
        let (id, from) = (x.id.clone(), venue(&x.from));
        let text = message(&x).render();
        lk(&core.inner.usdt_moves.open).insert(id.clone(), x);
        if new {
            stuck(core, &id, &why).await;
            deps.log(Level::Error, "core.usdt_transfer", Some(&from.0), format!("{id}: {why}"), None).await;
            deps.notify("usdt.relay_failed", Some(&from.0), &text).await;
        }
    }
}

/// «Проверено, снять». Принимает: ядро, ID, кто. Ошибки: записи нет или перевод ещё идёт.
pub async fn checked(core: &Core, id: &str, who: &str) -> Result<String, String> {
    if !lk(&core.inner.usdt_moves.open).get(id).is_some_and(|x| x.check.is_some()) {
        return Err(format!("перевод {id}: снимать нечего — записи нет или перевод ещё идёт"));
    }
    clear(core, id).await;
    let text = format!("Перевод USDT {id} проверен человеком ({who}) — запись снята");
    core.inner.deps.log(Level::Warn, "core.usdt_transfer", None, text.clone(), None).await;
    Ok(text)
}
