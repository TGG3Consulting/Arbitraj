//! Файл: notify/gas_menu.rs
//! Что делает: решение 497 (M1, Р13.12) — [Отмена] на первый вопрос «Продать?» (газ выше потолка) возвращает меню
//! сделки: запоминается сообщение записи, с которого нажали кнопку продажи (чат, сообщение, ключ записи); при отмене
//! ядру уходит GasConfirmNo {сделка, nonce: None} (снимает «спрошено», core/manual_gas.rs), а сообщение записи
//! правится обратно в текст и кнопки живой записи (mirror_view::record_message_for — тем же правилом, что зеркало).
//! Кто вызывает: notify/press_confirm.rs (remember при вопросе, cancelled при «Отмена»).
//! От чего зависит: mirror_view.rs, press_run.rs, roles.rs, core (command).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use crate::core::types::ManualAction;
use crate::storage::journal::Level;

use super::mirror_state::Pending;
use super::press::Ctx;
use super::tg_buttons::{CallbackQuery, CbMessage};

/// Сделка → (чат, сообщение записи, ключ записи).
/// Чат, сообщение записи, ключ записи.
type Menu = (String, i64, String);

static MENU: LazyLock<Mutex<HashMap<String, Menu>>> = LazyLock::new(Default::default);

/// Запоминает сообщение записи для сделки. Принимает: сделка, чат, сообщение, ключ записи (None — не запись). Ошибок нет.
pub fn remember(deal: &str, chat: &str, msg: i64, key: Option<&String>) {
    if let Some(k) = key {
        MENU.lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(deal.to_string(), (chat.to_string(), msg, k.clone()));
    }
}

impl Ctx<'_> {
    /// Что делает: «Отмена» вопроса «Продать?» (GasConfirm без nonce): GasConfirmNo ядру и меню сделки обратно на
    /// сообщение записи. Принимает: нажатие, сообщение вопроса, ожидание. Возвращает: true — обработано. Ошибок нет.
    pub(super) async fn gas_cancelled(
        &self,
        q: &CallbackQuery,
        msg: &CbMessage,
        p: &Pending,
    ) -> bool {
        let ManualAction::GasConfirm { deal, nonce: None } = &p.action else {
            return false;
        };
        let no = Pending {
            key: None,
            action: ManualAction::GasConfirmNo {
                deal: deal.clone(),
                nonce: None,
            },
            title: p.title.clone(),
            question: p.question.clone(),
        };
        let (text, _) = super::press_run::run_pending_full(
            self.core,
            self.journal,
            self.state,
            &no,
            &q.from,
            msg.chat.id,
        )
        .await;
        let back = MENU.lock().unwrap_or_else(|p| p.into_inner()).remove(deal);
        // Команда продажи не выполнена (ждала «Да») — отметка «выполнено» записи снимается, кнопки снова доступны.
        if let Some((_, _, key)) = &back {
            super::mirror_state::lock(self.state).done.remove(key);
        }
        if let Some((chat, id, key)) = back
            && let Some(r) = self.live_record(&key)
        {
            let all = self.role == super::roles::Role::Failures;
            let (t, kb) = super::mirror_view::record_message_for(&r, all);
            let html = super::alert::telegram(&t);
            if let Err(e) = self.tg.edit_html(&chat, id, &html, kb).await {
                self.log(
                    Level::Warn,
                    format!("Меню сделки {deal} не восстановлено: {e}"),
                )
                .await;
            }
        }
        let base = msg.text.clone().unwrap_or_else(|| p.question.clone());
        let _ = self
            .tg
            .edit_text_markup(
                &msg.chat.id.to_string(),
                msg.message_id,
                &format!("{base}\n\n{text}"),
                None,
            )
            .await;
        self.answer(&q.id, Some("Отменено")).await;
        true
    }
}
