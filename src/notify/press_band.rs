//! Файл: notify/press_band.rs
//! Что делает: решение 521 — кнопки Telegram после ответа «Коридор цены биржи» ручной кнопки продажи
//! (core/sell_band.rs): вопрос «Продать по рынку» (показ % убытка, ордера нет) и вопрос «Лучшая цена» (только чтение);
//! после показа % — вопрос «Да, продать по рынку» (SellBandConfirm; срок notify.dialog_ttl_s — денежная команда,
//! press_event_ttl.rs money_action); убыток ухудшился больше допуска — снова тот же вопрос с новым %.
//! Остальные кнопки записи («Продано вручную», «Беру на себя») не трогаются — запись на прежнем шаге.
//! Кто вызывает: notify/press_confirm.rs (после итога команды).
//! От чего зависит: core/sell_band.rs (BLOCK, key_of), core/sell_band_cmd.rs (ASK), press_event.rs (pending).
//! Настройки: нет.

use crate::core::types::ManualAction;

use super::press::Ctx;
use super::press_event::pending;

impl Ctx<'_> {
    /// Что делает: вопросы решения 521 ответом на сообщение (см. шапку). Принимает: итог команды, команду, id сообщения.
    /// Ошибок нет (ключа нет — ничего).
    pub(super) async fn band_followup(&self, text: &str, action: &ManualAction, reply_to: i64) {
        let Some(key) = crate::core::sell_band::key_of(self.core, action) else {
            return;
        };
        if text.contains(crate::core::sell_band_cmd::ASK) && text.trim_end().ends_with("Продать?") {
            let a = ManualAction::SellBandConfirm { key };
            let p = pending(a, Some("Продать по рынку"), text.to_string());
            return self.ask("", Some(reply_to), p).await;
        }
        let ours = matches!(
            action,
            ManualAction::SellBandBest { .. } | ManualAction::SellBandMarket { .. } | ManualAction::SellBandConfirm { .. }
        );
        if ours || !text.contains(crate::core::sell_band::BLOCK) {
            return;
        }
        let q = "Показать убыток продажи по рынку (свежий стакан и граница рыночной продажи биржи)? Ордера нет.";
        let m = ManualAction::SellBandMarket { key: key.clone() };
        self.ask("", Some(reply_to), pending(m, Some("Показать убыток по рынку"), q.into())).await;
        let b = ManualAction::SellBandBest { key };
        self.ask("", Some(reply_to), pending(b, Some("Узнать лучшую цену"), "Лучшая цена сейчас?".into())).await;
    }
}
