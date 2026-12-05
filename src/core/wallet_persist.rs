//! Файл: core/wallet_persist.rs
//! Что делает: решение 497 (W1, Р16.3, Р17.4; тексты — spec-T-v9 §3.6) — реакция ядра на итог асинхронной записи
//! состояния кошелька DEX (событие WalletPersist адаптера): счёт ошибок подряд по кошельку (Risk.wallet_persist), ворота
//! новых входов кошелька при счёте ≥ wallet.persist_errors_max (начатые сделки доводятся; не задана — ворот нет),
//! уведомления wallet.persist_failed (первая ошибка серии и закрытие ворот) и wallet.persist_ok (первая удача после
//! серии). Повтора по таймеру нет.
//! Кто вызывает: core/tick_slow.rs (Touched::WalletPersist), core/wallet_queue_gate.rs (closed).
//! От чего зависит: engine.rs, risk.rs (Risk), wallet_pause.rs (key), deps.rs (notify), settings.
//! Настройки: wallet.persist_errors_max (необязательная).

use crate::core::types::{DexAccountId, VenueId, WalletPersist};
use crate::settings::read::At;

use super::engine::{Core, lk};

/// Предел ошибок записи подряд (решение 497).
pub const MAX: &str = "wallet.persist_errors_max";

/// Ключ учёта кошелька. Ошибок нет.
fn key(core: &Core, venue: &VenueId, account: Option<&DexAccountId>) -> String {
    super::wallet_pause::key(core, venue, account.map_or("", |a| a.0.as_str()))
}

/// Предел из настроек (не задана — None). Ошибок нет.
fn max(core: &Core) -> Option<u64> {
    core.inner.deps.settings.integer(MAX, At::default()).ok()
}

/// Закрыты ли ворота кошелька по ошибкам записи. Принимает: ядро, площадку DEX, кошелёк. Возвращает: причина или
/// None. Ошибок нет.
pub fn closed(core: &Core, venue: &VenueId, account: Option<&DexAccountId>) -> Option<String> {
    let m = max(core)?;
    let k = key(core, venue, account);
    let n = *lk(&core.inner.risk).wallet_persist.get(&k)?;
    (n >= m).then(|| {
        format!("ошибок записи состояния кошелька подряд: {n} (предел {MAX} = {m}) — новые сделки этим кошельком не открываются")
    })
}

/// Что сделать по причине (spec-T §3.6). Ошибок нет.
fn action(reason: &str) -> &'static str {
    match reason {
        "нет места на диске" => {
            "освободите место на диске сервера (каталог базы бота); бот продолжит запись сам"
        }
        "база занята" => {
            "проверьте, не открыта ли база бота другой программой (копирование, просмотрщик SQLite) — закройте её"
        }
        "нет прав на файл" => {
            "проверьте владельца и права файла базы и каталога (пользователь, под которым запущен бот)"
        }
        "диск или файл повреждён" => {
            "проверьте диск сервера (журнал системы, SMART); не перезапускайте бот до проверки, сообщите Claude"
        }
        _ => "сообщите Claude текст ошибки",
    }
}

/// Итог записи от адаптера. Принимает: ядро, событие. Ошибок нет: уведомления — по каталогу.
pub async fn on(core: &Core, p: WalletPersist) {
    let k = key(core, &p.venue, p.account.as_ref());
    let limit = max(core);
    let was = {
        let mut r = lk(&core.inner.risk);
        let was = r.wallet_persist.get(&k).copied().unwrap_or(0);
        if p.ok {
            r.wallet_persist.remove(&k);
        } else {
            r.wallet_persist.insert(k.clone(), p.streak);
        }
        was
    };
    let name = p.account.as_ref().map_or_else(
        || "без счёта".to_string(),
        |w| {
            let accounts = core.inner.deps.settings.accounts();
            accounts
                .wallet(&w.0)
                .map_or_else(|| w.0.clone(), |x| x.name)
        },
    );
    let venue = Some(p.venue.0.as_str());
    if p.ok {
        let gate = limit.is_some_and(|m| was >= m);
        let tail = if gate {
            "; новые сделки снова открываются"
        } else {
            ""
        };
        let text = format!(
            "🟢 Состояние кошелька снова записывается\n🟢 кошелёк {name}: запись в базу восстановилась после {} ошибок{tail}",
            p.streak.max(was)
        );
        return core
            .inner
            .deps
            .notify("wallet.persist_ok", venue, &text)
            .await;
    }
    let reason = p.reason.clone().unwrap_or_else(|| "другое".into());
    let what = if reason == "другое" {
        p.text.clone()
    } else {
        reason.clone()
    };
    if limit == Some(p.streak) {
        let text = format!(
            "❗🔴 Кошелёк {name} не открывает новых сделок\n❗🔴 ошибок записи подряд: {} (предел {MAX} = {}) — {what}. Начатые сделки доводятся.\nЧто сделать: {}.",
            p.streak,
            p.streak,
            action(&reason)
        );
        core.inner
            .deps
            .notify("wallet.persist_failed", venue, &text)
            .await;
    }
    if p.streak != 1 {
        return;
    }
    let gate = match limit {
        Some(m) if p.streak >= m => {
            "\nНовые сделки этим кошельком не открываются; начатые доводятся.".to_string()
        }
        Some(m) => format!("\nДо закрытия новых сделок: ещё {} ошибок.", m - p.streak),
        None => String::new(),
    };
    let text = format!(
        "❗🔴 Не записывается состояние кошелька\n❗🔴 кошелёк {name}: ошибка записи в базу {} раз(а) подряд — {what}.\nЧто сделать: {}.{gate}\nТекст ошибки: {}",
        p.streak,
        action(&reason),
        p.text
    );
    core.inner
        .deps
        .notify("wallet.persist_failed", venue, &text)
        .await;
}
