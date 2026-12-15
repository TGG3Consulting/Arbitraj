//! Файл: core/net_cash_migrate.rs
//! Что делает: перенос валюты сети в настройки живой базы (решение 530). До шага 5 валюта учёта была зашита в код
//! (LEDGER_QUOTE = USDT), а настройки dex.net_currency не было; значения по умолчанию у неё нет. Чтобы уже торговавший
//! бот (живая база BSC) работал как раньше, при запуске: в учёте есть сделки, у площадки DEX сети старых записей (сеть
//! по умолчанию — записи без сети) валюта сети не задана, а её venue.quote_asset прочитана — она записывается в
//! dex.net_currency этой площадки (история настроек, автор «миграция валюты сети») и в журнал core.net_cash.
//! Один раз: дальше значение задано. Новая база (сделок нет) и другие сети — не трогаются: валюту задаёт человек.
//! Кто вызывает: engine.rs (Core::start, после ledger::load).
//! От чего зависит: net_cash.rs (dex_of_tag), settings/net_currency.rs, settings/store.rs (set), engine.rs.
//! Настройки: dex.net_currency (запись), venue.quote_asset (чтение) — у площадки DEX сети по умолчанию.

use serde_json::json;

use crate::settings::net_currency::{self, KEY};
use crate::settings::read::At;
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::engine::{Core, lk};

/// Автор записи в истории настроек.
const BY: &str = "миграция валюты сети (решение 530)";

/// Что делает: перенос (см. шапку). Принимает: ядро после загрузки сделок. Ошибок нет: всё — в журнал.
pub async fn run(core: &Core) {
    if lk(&core.inner.deals).is_empty() {
        return;
    }
    let s = &core.inner.deps.settings;
    let Ok(dex) = super::net_cash::dex_of_tag(core, None) else {
        return;
    };
    if net_currency::of(s, &dex.0).is_ok() {
        return;
    }
    let at = At {
        venue: Some(&dex.0),
        coin: None,
    };
    let deps = &core.inner.deps;
    let q = match s.text("venue.quote_asset", at) {
        Ok(q) if !q.trim().is_empty() => q.trim().to_string(),
        _ => {
            let m = format!(
                "{}: бот уже торговал, но venue.quote_asset не прочитана — валюта сети не перенесена, задайте {KEY}",
                dex.0
            );
            deps.log(Level::Warn, "core.net_cash", Some(&dex.0), m, None)
                .await;
            return;
        }
    };
    let res = s
        .set(KEY, Scope::Venue(dex.0.clone()), Some(json!(q)), BY)
        .await;
    let (lvl, m) = match res {
        Ok(_) => (
            Level::Info,
            format!(
                "{}: валюта сети {q} записана в {KEY} (бот уже торговал; из venue.quote_asset)",
                dex.0
            ),
        ),
        Err(e) => (
            Level::Error,
            format!("{}: валюта сети не записана в {KEY}: {e:?}", dex.0),
        ),
    };
    deps.log(lvl, "core.net_cash", Some(&dex.0), m, None).await;
}
