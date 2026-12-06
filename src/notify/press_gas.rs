//! Файл: notify/press_gas.rs
//! Что делает: решение 497 (spec-T Б) — кнопки «Купить газ: <биржа>» (e:gb.<биржа>.<кошелёк>.<площадка DEX>) и
//! «Повторить вывод» (e:rw.…) тревоги gas.buy_needed (чат «Неудачные»): «Купить газ» — вопрос суммы с ForceReply
//! («Сколько USDT потратить на <тикер> на <Биржа> для кошелька <имя>?»), ответ числом (notify/tg_commands.rs amount →
//! gas_amount) — план ядра (core/gas_buy_plan.rs: данные биржи) и подтверждение «Да, купить газ» / «Отмена»
//! (press_confirm.rs ask) с суммой, ожидаемым количеством, комиссией вывода и сколько придёт; меньше нужного —
//! предупреждение строкой; отказ плана — причина ответом. «Да» — команда ядра ManualAction::BuyGas отдельной задачей
//! (press_confirm.rs → ctl/progress.rs). «Повторить вывод» — сразу вопрос «Да» (RetryGasWithdraw).
//! Кто вызывает: notify/press_event_money.rs (money_button), notify/tg_commands.rs (ответ суммой).
//! От чего зависит: core/gas_buy_plan.rs, core/queue_gas.rs (нужно), press_confirm.rs, mirror_state.rs (prompts),
//! tg_methods.rs (force_reply).
//! Настройки: нет.
//!
//! ForceReply: https://core.telegram.org/bots/api#forcereply

use rust_decimal::Decimal;

use crate::core::types::{ManualAction, VenueId};
use crate::storage::journal::Level;

use super::mirror_state::{Pending, Prompt, lock};
use super::press::Ctx;
use super::press_event::{BAD, pending};
use super::tg_buttons::{CallbackQuery, CbMessage};
use super::tg_methods::force_reply;

/// Код вопроса суммы «Купить газ» в prompts.
pub const PROMPT: &str = "gb";

/// Разбор «<биржа>.<кошелёк>.<площадка DEX>». Ошибок нет: неверно — None.
fn parts(arg: &str) -> Option<(&str, &str, &str)> {
    let mut it = arg.splitn(3, '.');
    Some((it.next()?, it.next()?, it.next()?))
}

impl Ctx<'_> {
    /// «Купить газ»: вопрос суммы с ForceReply. Принимает: нажатие, сообщение, данные. Ошибок нет.
    pub async fn gas_button(&self, q: &CallbackQuery, msg: &CbMessage, arg: &str) {
        let Some((cex, wallet, dex)) = parts(arg) else {
            return self.answer(&q.id, Some(BAD)).await;
        };
        let name = self
            .settings
            .accounts()
            .wallet(wallet)
            .map_or_else(|| wallet.to_string(), |w| w.name);
        let ticker =
            crate::core::gas_ticker::for_venue(self.core, &VenueId(dex.into())).unwrap_or_default();
        let text = format!(
            "Сколько USDT потратить на {ticker} на {} для кошелька {name}?\nОтветьте на это сообщение числом.",
            super::human::venue(cex)
        );
        match self
            .tg
            .send_markup(
                self.chat,
                &text,
                Some(force_reply("число")),
                Some(msg.message_id),
            )
            .await
        {
            Ok(id) => {
                lock(self.state).prompts.insert(
                    (msg.chat.id, id),
                    Prompt {
                        key: arg.to_string(),
                        code: PROMPT.into(),
                    },
                );
                self.answer(&q.id, Some("Введите сумму USDT ответом на сообщение бота"))
                    .await;
            }
            Err(e) => {
                self.answer(&q.id, Some("Не удалось спросить сумму — смотрите журнал"))
                    .await;
                self.log(
                    Level::Error,
                    format!("«Купить газ»: вопрос суммы не отправлен: {e}"),
                )
                .await;
            }
        }
    }

    /// «Повторить вывод»: вопрос «Да». Ошибки: текст для нажавшего.
    pub fn gas_retry(&self, arg: &str) -> Result<Pending, String> {
        let (cex, wallet, dex) = parts(arg).ok_or(BAD)?;
        let b = crate::core::gas_buy::current(wallet)
            .ok_or("Повторить вывод нечего: покупки газа не было")?;
        let q = format!(
            "Повторить вывод купленного газа ({}) с {} на кошелёк {}?",
            crate::core::gas_buy::stage_text(&b.stage),
            super::human::venue(cex),
            self.settings
                .accounts()
                .wallet(wallet)
                .map_or_else(|| wallet.to_string(), |w| w.name)
        );
        let action = ManualAction::RetryGasWithdraw {
            dex: dex.into(),
            wallet: wallet.into(),
            cex: cex.into(),
        };
        Ok(pending(action, None, q))
    }

    /// Ответ суммой на «Купить газ»: план ядра и вопрос «Да». Принимает: данные кнопки, текст ответа, id сообщения,
    /// кто. Ошибок нет: отказ — ответом.
    pub async fn gas_amount(&self, arg: &str, text: &str, reply_to: i64, who: &str) {
        let Some((cex, wallet, dex)) = parts(arg) else {
            return self.say(BAD, Some(reply_to)).await;
        };
        self.log(
            Level::Info,
            format!(
                "Telegram: {who} ввёл сумму «{}» для «Купить газ» ({arg})",
                text.trim()
            ),
        )
        .await;
        let Ok(usdt) = text.trim().replace(',', ".").parse::<Decimal>() else {
            return self
                .say(
                    &format!("Купить газ: «{}» — не число", text.trim()),
                    Some(reply_to),
                )
                .await;
        };
        let (dv, cv) = (VenueId(dex.into()), VenueId(cex.into()));
        let p = match crate::core::gas_buy_plan::plan(self.core, &dv, wallet, &cv, usdt).await {
            Ok(p) => p,
            Err(why) => return self.say(&why, Some(reply_to)).await,
        };
        let t = &p.ticker;
        let mut q = format!(
            "Купить {t} на {} на {usdt} USDT (≈ {} {t} по стакану), вывести по BSC на кошелёк {}. Комиссия вывода {} {t}, \
             придёт ≈ {} {t}.",
            super::human::venue(cex),
            p.qty.normalize(),
            p.name,
            p.withdraw_fee.normalize(),
            p.arrives.normalize()
        );
        if let Some(need) = crate::core::queue_gas::need_of(dex, wallet)
            && p.arrives < need
        {
            q.push_str(&format!(
                "\nПридёт меньше нужного ({} {t}).",
                need.normalize()
            ));
        }
        let action = ManualAction::BuyGas {
            dex: dex.into(),
            wallet: wallet.into(),
            cex: cex.into(),
            usdt: usdt.normalize().to_string(),
        };
        self.ask(
            "",
            Some(reply_to),
            pending(action, Some("Да, купить газ"), q),
        )
        .await;
    }
}
