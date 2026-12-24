//! Файл: tests/telegram_second_ask_613.rs
//! Что проверяет: решение 613 (п. 7) — «Перегнать», когда прошлый перевод мог уйти, из Telegram целиком: кнопка записи → первый
//! вопрос → «Да» → второй вопрос → «Да» → команда ядру. Настоящие ядро, обработчик нажатий (notify/press.rs) и клиент Bot
//! API; вместо api.telegram.org — локальный сервер, который отвечает по документации («Making requests»: ok, result) и
//! запоминает запросы. Нажатия — по кнопкам, которые бот сам прислал.
//! - после первого «Да» команда ядру не уходит, деньги не двигаются;
//! - «Отмена» на втором вопросе — запись прежняя;
//! - второе «Да» — одна команда; повторное нажатие команду не повторяет.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::{core, notify}, tests/{bot_api_613_common, usdt_return_common}.

mod bot_api_613_common;
mod usdt_return_common;

use std::time::Duration;

use arb::core::Core;
use arb::core::cash_return_state::{UsdtReturn, Why, mark_not_returned};
use arb::core::deal::Step;
use arb::core::ledger::save;
use arb::core::types::{RecordKind, VenueId};
use arb::notify::press::Ctx;
use arb::notify::roles::Role;
use arb::notify::telegram::Telegram;
use arb::notify::tg_buttons::CallbackQuery;
use arb::storage::journal::Journal;
use bot_api_613_common::{Calls, bot_api};
use rust_decimal::Decimal;
use serde_json::json;
use usdt_return_common::{dir, doge, entries, start};
use zeroize::Zeroizing;

const CHAT: i64 = 100;
const DEAL: &str = "c1DOGE";

/// Чат «Общий» с этим сервером.
struct Chat {
    tg: Telegram,
    calls: Calls,
    core: Core,
    journal: Journal,
    state: arb::notify::mirror_state::Shared,
    ctl: arb::notify::ctl::sessions::Shared,
}

impl Chat {
    /// Нажатие кнопки `data` в сообщении `id`.
    async fn press(&self, id: i64, data: &str) {
        let q: CallbackQuery = serde_json::from_value(json!({
            "id": "q", "data": data, "from": { "id": 7, "first_name": "Человек" },
            "message": { "message_id": id, "date": 1, "chat": { "id": CHAT }, "text": "вопрос" },
        }))
        .unwrap();
        let settings = &self.core.inner.deps.settings;
        let chat = CHAT.to_string();
        let (tg, core, journal, state, ctl) = (&self.tg, &self.core, &self.journal, &self.state, &self.ctl);
        Ctx { tg, chat: &chat, role: Role::General, bot: "bot", core, journal, settings, state, ctl }.handle(q).await;
    }

    /// Последний вопрос: номер сообщения, текст, callback_data кнопок «Да» и «Отмена».
    fn question(&self) -> (i64, String, String, String) {
        let calls = self.calls.lock().unwrap();
        let (i, (_, p)) = calls.iter().enumerate().rfind(|(_, (m, _))| m == "sendMessage").expect("вопрос задан");
        let row = &p["reply_markup"]["inline_keyboard"][0];
        let data = |n: usize| row[n]["callback_data"].as_str().unwrap().to_string();
        (i as i64 + 1, p["text"].as_str().unwrap().to_string(), data(0), data(1))
    }

    fn key(&self) -> Option<String> {
        self.core.manual_records().into_iter().find(|r| r.kind == RecordKind::UsdtReturn).map(|r| r.key)
    }

    /// Сколько раз команда дошла до ядра.
    async fn commands(&self) -> usize {
        entries(&self.journal, "core.command", DEAL).await.len()
    }
}

fn state(core: &Core) -> UsdtReturn {
    core.deals().into_iter().find(|d| d.id == DEAL).unwrap().usdt_return.unwrap()
}

/// Сделка, чей возврат мог уйти, и чат.
async fn chat() -> Chat {
    let (core, journal) = start(&dir("613tg"), None).await;
    let mut x = doge(DEAL);
    x.step = Step::Closed;
    save(&core, &x).await;
    mark_not_returned(&core, DEAL, Decimal::new(8310, 2), &VenueId("mexc".into()), Why::maybe("ответа площадки нет")).await;
    let (url, calls) = bot_api().await;
    let tg = Telegram::new(reqwest::Client::new(), &url, Zeroizing::new("1:t".into()), Duration::from_secs(5));
    Chat { tg, calls, core, journal, state: Default::default(), ctl: Default::default() }
}

#[tokio::test]
async fn money_moves_only_after_the_second_yes() {
    let c = chat().await;
    let button = format!("usdt_retry:{}", c.key().unwrap());
    c.press(1, &button).await;
    let (first, text, yes, _) = c.question();
    assert!(text.contains("мог уйти"), "{text}");
    c.press(first, &yes).await;
    let (second, text, yes2, no2) = c.question();
    assert!(second > first && text.contains("Второе подтверждение"), "{text}");
    assert_eq!(c.commands().await, 0, "после первого «Да» команды нет");
    // «Отмена»: запись прежняя, начинать сначала.
    c.press(second, &no2).await;
    assert!(matches!(state(&c.core), UsdtReturn::NotReturned { .. }) && c.commands().await == 0);
    c.press(second, &yes2).await;
    assert_eq!(c.commands().await, 0, "отменённый вопрос не исполняется");
    // Снова, теперь дважды «Да»: одна команда.
    c.press(1, &button).await;
    let (first, _, yes, _) = c.question();
    c.press(first, &yes).await;
    let (second, _, yes2, _) = c.question();
    c.press(second, &yes2).await;
    assert_eq!(c.commands().await, 1);
    c.press(second, &yes2).await;
    assert_eq!(c.commands().await, 1, "повторное нажатие команду не повторяет");
}
