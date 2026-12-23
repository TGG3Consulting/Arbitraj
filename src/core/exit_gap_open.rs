//! Файл: core/exit_gap_open.rs
//! Что делает: снятие авто-закрытия монеты по выходу продажи (решения 248 и 609, core/exit_gap.rs) — свежая проверка
//! налогов монеты дала налог продажи, сходящийся с замером в пределах guard.exit_gap_pct: отметка, заметка и налог по
//! замеру снимаются, журнал и уведомление.
//! Решение 609, монеты, закрытые по 248 (без измеренного налога): там разрыв мог быть движением цены. Сама монета не
//! открывается: свежая проверка с прежним модельным налогом этого не доказывает — у SMARS она и после отката давала
//! 7.67 % при настоящих 8.8–10 % (docs/notes/reflection-facts-2026-11-10.md), и монета со скрытым налогом открылась бы.
//! В заметку («Монеты» → ручной список) дописывается «закрыта автоматически, налог сейчас X % — проверьте»; снимает
//! человек. Заметка меняется только при смене X (десятые доли процента).
//! Кто вызывает: core/tick_slow.rs (Touched::CoinCheck).
//! От чего зависит: core/exit_gap.rs (matches, начала заметок), blacklist.rs, engine.rs, deps.rs, settings.
//! Настройки: guard.exit_gap_pct; пишет coin.blocked, coin.blocked_note, coin.exit_tax_seen_pct (по монете).

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{CheckState, CoinCheck};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::Core;
use super::exit_gap::{AUTHOR, CODE, NOTE_HEAD, NOTE_TAX, matches};

/// Начало дописки к заметке монеты, закрытой по 248.
const NOW: &str = " | Закрыта автоматически, налог сейчас ";

/// Заметка монеты, закрытой по 248, с налогом свежей проверки. None — закрыта не по 248 или заметка та же. Ошибок нет.
pub fn hint(note: &str, tax: Decimal) -> Option<String> {
    let base = note
        .starts_with(NOTE_HEAD)
        .then(|| note.split(NOW).next())??;
    let text = format!("{base}{NOW}{}% — проверьте", tax.round_dp(1).normalize());
    (text != note).then_some(text)
}

/// Свежая проверка налогов монеты: авто-закрытие решений 248 и 609 снимается, если налог продажи сошёлся с замером
/// (matches); не сошёлся — у закрытой по 248 обновляется заметка (hint). Человек уже снял отметку — налог по замеру
/// стирается молча. Ошибок нет.
pub async fn on_check(core: &Core, c: &CoinCheck) {
    let CheckState::Known(t) = &c.taxes else {
        return;
    };
    let deps = &core.inner.deps;
    let s = &deps.settings;
    let scope = super::blacklist::coin_scope(&c.asset);
    let Some(seen) = s
        .get_exact("coin.exit_tax_seen_pct", &scope)
        .and_then(|v| v.as_str().and_then(|x| x.parse::<Decimal>().ok()))
    else {
        return;
    };
    let blocked = s
        .get_exact("coin.blocked", &scope)
        .and_then(|v| v.as_bool())
        == Some(true);
    let note = s
        .get_exact("coin.blocked_note", &scope)
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|n| blocked && (n.starts_with(NOTE_HEAD) || n.starts_with(NOTE_TAX)));
    let Some(note) = note else {
        let _ = s.set("coin.exit_tax_seen_pct", scope, None, AUTHOR).await;
        return;
    };
    let Ok(max) = s.decimal("guard.exit_gap_pct", At::default()) else {
        return;
    };
    if !matches(seen, t.sell_pct, max) {
        if let Some(text) = hint(&note, t.sell_pct) {
            let text = Some(Value::String(text));
            let _ = s.set("coin.blocked_note", scope, text, AUTHOR).await;
        }
        return;
    }
    let set = async {
        s.set("coin.blocked", scope.clone(), None, AUTHOR).await?;
        s.set("coin.blocked_note", scope.clone(), None, AUTHOR)
            .await?;
        s.set("coin.exit_tax_seen_pct", scope, None, AUTHOR).await
    };
    let head = format!(
        "{}: проверка налогов ({}) дала налог продажи {}% — сходится с замером ~{}% (допуск guard.exit_gap_pct {max}%)",
        c.asset.ticker,
        c.venue.0,
        t.sell_pct.round_dp(4).normalize(),
        seen.normalize()
    );
    let text = match set.await {
        Ok(_) => format!("{head}: монета снова открыта для входа (решение 248)"),
        Err(e) => format!("{head}; снять отметку не удалось ({e}) — снимите на «Монетах»"),
    };
    deps.log(Level::Info, "core.exit_gap", Some(&c.venue.0), &text, None)
        .await;
    deps.notify(CODE, Some(&c.venue.0), &text).await;
}
