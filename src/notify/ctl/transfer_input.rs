//! Файл: notify/ctl/transfer_input.rs
//! Что делает: диалог «Перевести USDT» чата «Управление» (решение 176; продолжение transfer_press.rs — размер файла):
//! «Ввести сумму» — вопрос с ForceReply, ответ числом → сводка (или шаг «Сколько» с причиной); «Отправить» — сводка
//! заново (проверка ядра cash_transfer_plan::quote), вопрос «Да, перевести USDT» с суммой, комиссией, сколько дойдёт и
//! направлением (press_confirm.rs ask) → команда ядра TransferUsdt; диалог при этом закрывается (второе «Отправить» —
//! «экран устарел»).
//! Кто вызывает: notify/ctl/transfer_press.rs (ctl_transfer), notify/ctl/press.rs (ctl_message).
//! От чего зависит: ctl/sessions.rs, ctl/transfer.rs (n), core/cash_sources.rs, core/cash_transfer_plan.rs,
//! press_confirm.rs (ask), tg_methods.rs (force_reply).
//! Настройки: notify.dialog_ttl_s, ui.balances_refresh_ms (через Core::balances_age).
//!
//! ForceReply: https://core.telegram.org/bots/api#forcereply

use rust_decimal::Decimal;

use crate::core::cash_sources as src;
use crate::core::cash_transfer_check::End;
use crate::core::cash_transfer_plan as plan;
use crate::core::types::ManualAction;
use crate::storage::journal::Level;

use super::super::mirror_state::Pending;
use super::super::press::Ctx;
use super::super::tg_buttons::{CallbackQuery, InMessage};
use super::super::prompt::ASK;
use super::super::tg_methods::force_reply;
use super::kb::Screen;
use super::press::STALE;
use super::sessions::{Dialog, Sess, Step, lock};
use super::transfer::n;

impl Ctx<'_> {
    /// «Ввести сумму»: вопрос с ForceReply (ответ — transfer_typed). Ошибок нет.
    pub(super) async fn transfer_ask_amount(
        &self,
        q: &CallbackQuery,
        sid: u64,
        s: &Sess,
        d: &Dialog,
    ) {
        let w = d.withdrawable.map(n).unwrap_or_else(|| "—".into());
        let text =
            format!("Сколько USDT перевести? Можно вывести {w}. {ASK}");
        match self
            .tg
            .send_markup(
                &s.chat.to_string(),
                &text,
                Some(force_reply("USDT")),
                Some(s.msg),
            )
            .await
        {
            Ok(id) => {
                lock(self.ctl).prompts.insert((s.chat, id), sid);
                self.answer(&q.id, Some("Введите сумму ответом на сообщение бота"))
                    .await;
            }
            Err(e) => {
                self.answer(&q.id, Some("Не удалось спросить сумму — смотрите журнал"))
                    .await;
                self.log(
                    Level::Error,
                    format!("Перевод USDT: вопрос суммы не отправлен: {e}"),
                )
                .await;
            }
        }
    }

    /// Ответ на вопрос суммы: число → сводка (или шаг «Сколько» с причиной). Ошибок нет.
    pub async fn transfer_typed(&self, sid: u64, text: &str, m: &InMessage, who: &str) {
        let got = self.ttl().ok().and_then(|t| lock(self.ctl).get(sid, t));
        let Some((s, Some(mut d))) = got.map(|s| (s.clone(), s.dialog)) else {
            return self.say(STALE, Some(m.message_id)).await;
        };
        self.log(
            Level::Info,
            format!("Telegram: {who} ввёл сумму перевода «{}»", text.trim()),
        )
        .await;
        match text.trim().replace(',', ".").parse::<Decimal>() {
            Ok(a) if a > Decimal::ZERO => (d.amount, d.step) = (Some(a), Step::Summary),
            _ => d.error = Some(format!("«{}» — не число больше нуля", text.trim())),
        }
        self.transfer_show(s.chat, Some(s.msg), d).await;
    }

    /// «Отправить»: вопрос «Да, перевести USDT» с суммой и направлением; диалог закрывается. Ошибок нет.
    pub(super) async fn transfer_go(&self, q: &CallbackQuery, sid: u64, s: &Sess, d: &Dialog) {
        let (Some(f), Some(t), Some(a)) = (&d.from, &d.to, d.amount) else {
            return self.answer(&q.id, Some(STALE)).await;
        };
        let p = match transfer_pending(self.core, f, t, Some(a)).await {
            Ok(p) => p,
            Err(e) => return self.answer(&q.id, Some(&e)).await,
        };
        lock(self.ctl).sess.remove(&sid);
        let done = Screen::new(format!("{}\n\nПодтвердите кнопкой «Да» ниже.", s.shown));
        let _ = self.put_screen(s.chat, Some(s.msg), &done).await;
        self.ask(&q.id, Some(s.msg), p).await;
    }
}

/// Вопрос «Да, перевести USDT» с суммой, комиссией и направлением по свежей сводке ядра (cash_transfer_plan::quote —
/// та же проверка, что у интерфейса и команды). Решение 408: и кнопки тревог (notify/press_event_money.rs).
/// Принимает: ядро, откуда, куда, сумму (None — всё, что можно вывести). Возвращает: ожидание с TransferUsdt.
/// Ошибки: «Перевести нельзя: причина».
pub async fn transfer_pending(
    core: &crate::core::Core,
    f: &End,
    t: &End,
    a: Option<Decimal>,
) -> Result<Pending, String> {
    let qt = plan::quote(core, f, t, a)
        .await
        .map_err(|e| format!("Перевести нельзя: {e}"))?;
    let all = src::all(core, core.balances_age()).await;
    let (lf, lt) = (src::label_of(&all, f), src::label_of(&all, t));
    let fee = qt
        .fee
        .map(|x| format!("комиссия вывода {} {}", n(x), qt.ticker))
        .unwrap_or_else(|| format!("газ {} с кошелька", super::transfer::gas(&qt)));
    // Решение 533: сеть перевода — своя (Quote.net), не зашитая «BSC».
    let warn = qt.warn.as_ref().map(|w| format!("\n⚠️ {w}.")).unwrap_or_default();
    let question = format!(
        "Перевести {} {} с {lf} на {lt}? {fee}, дойдёт {} {}, сеть {} ({}).{warn}",
        n(qt.amount),
        qt.ticker,
        n(qt.arrives),
        qt.ticker,
        qt.net,
        qt.network
    );
    let wallet = |e: &End| e.wallet.as_ref().map(|w| w.0.clone());
    let action = ManualAction::TransferUsdt {
        from: f.venue.0.clone(),
        from_wallet: wallet(f),
        to: t.venue.0.clone(),
        to_wallet: wallet(t),
        amount: qt.amount.to_string(),
    };
    Ok(Pending {
        key: None,
        title: action.title().into(),
        action,
        question,
    })
}
