//! Файл: tests/telegram_sold_moved_621.rs
//! Что проверяет: решение 621 — вопрос «Продано вручную» назвал получателя, а пока человек вводил сумму, бот увидел отказ вывода:
//! монеты снова на отправителе (данные — tests/stop_621_common, Bot API — tests/bot_api_613_common).
//! - ответ на старое сообщение Telegram: сумма не записана, вопрос задан заново с новой площадкой; ответ на него закрывает сделку;
//! - команда с прежней площадкой (экран, старое «Да») или без площадки (вкладка до обновления): ядро отказывает, сделка не тронута;
//! - сумма в ответ на забытый вопрос (перезапуск) — «вопрос устарел»; прочие сообщения с числом бот не трогает.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::{core, notify}.

mod bot_api_613_common;
mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod stop_621_common;
mod usdt277_common;
mod usdt_return_common;

use std::time::Duration;

use arb::core::deal::Step;
use arb::core::types::ManualAction;
use arb::notify::human::venue;
use arb::notify::press::Ctx;
use arb::notify::roles::Role;
use arb::notify::telegram::Telegram;
use arb::settings::value::Scope;
use bot_api_613_common::{Calls, bot_api};
use replay_587_common::shop::Status;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use stop_621_common::{Case, d, stuck, tape};
use usdt_return_common::dir;
use usdt277_common::v;
use zeroize::Zeroizing;

const CHAT: i64 = 100;

struct Chat {
    tg: Telegram,
    calls: Calls,
    state: arb::notify::mirror_state::Shared,
    ctl: arb::notify::ctl::sessions::Shared,
}

impl Chat {
    async fn new() -> Self {
        let (url, calls) = bot_api().await;
        let tg = Telegram::new(reqwest::Client::new(), &url, Zeroizing::new("1:t".into()), Duration::from_secs(5));
        Self { tg, calls, state: Default::default(), ctl: Default::default() }
    }

    fn ctx<'a>(&'a self, c: &'a Case, chat: &'a str) -> Ctx<'a> {
        let settings = &c.core.inner.deps.settings;
        let (tg, core, journal, state, ctl) = (&self.tg, &c.core, &c.journal, &self.state, &self.ctl);
        Ctx { tg, chat, role: Role::General, bot: "bot", core, journal, settings, state, ctl }
    }

    /// Нажатие кнопки `data` в сообщении `id`.
    async fn press(&self, c: &Case, id: i64, data: &str) {
        let q = json!({
            "id": "q", "data": data, "from": { "id": 7, "first_name": "Человек" },
            "message": { "message_id": id, "date": 1, "chat": { "id": CHAT }, "text": "вопрос" },
        });
        self.ctx(c, &CHAT.to_string()).handle(serde_json::from_value(q).unwrap()).await;
    }

    /// Ответ `text` на сообщение бота `id`.
    async fn reply(&self, c: &Case, id: i64, text: &str) {
        self.say(c, Some((id, "вопрос")), text).await;
    }

    /// Сообщение человека; `to` — на какое сообщение ответ (номер, его текст).
    async fn say(&self, c: &Case, to: Option<(i64, &str)>, text: &str) {
        let to = to.map(|(id, text)| json!({ "message_id": id, "date": 1, "chat": { "id": CHAT }, "text": text }));
        let m = json!({
            "message_id": 900, "chat": { "id": CHAT }, "from": { "id": 7, "first_name": "Человек" }, "text": text,
            "reply_to_message": to,
        });
        self.ctx(c, &CHAT.to_string()).message(serde_json::from_value(m).unwrap()).await;
    }

    /// Последнее сообщение бота: номер, текст, разметка.
    fn last(&self) -> (i64, String, Value) {
        let calls = self.calls.lock().unwrap();
        let (i, (_, p)) = calls.iter().enumerate().rfind(|(_, (m, _))| m == "sendMessage").expect("сообщение есть");
        (i as i64 + 1, p["text"].as_str().unwrap().to_string(), p["reply_markup"].clone())
    }
}

/// Остановленная сделка, чьи монеты ещё в пути.
async fn halted(name: &str, id: &'static str) -> Case {
    let mut c = stuck(&dir(name), id, tape(true)).await;
    // Команду из Telegram ядро принимает только из настроенного чата (commands.rs run_command).
    let settings = &c.core.inner.deps.settings;
    settings.set("notify.telegram_chat", Scope::Global, Some(json!(CHAT.to_string())), "тест").await.unwrap();
    c.stop().await;
    c.halt().await;
    c
}

/// Биржа отменила вывод, бот это увидел.
async fn refuse(c: &Case) {
    *c.cex.tape.status.lock().unwrap() = Status::Rejected;
    c.search("перевода не было").await;
}

#[tokio::test]
async fn answer_to_the_old_message_is_asked_again() {
    let c = halted("621tg", "t1CAKE").await;
    let chat = Chat::new().await;
    chat.press(&c, 1, "sold_man:d.t1CAKE").await;
    let (old, text, _) = chat.last();
    assert!(text.contains(&format!("вы получили на {}", venue("bsc_dex"))), "{text}");
    refuse(&c).await;
    chat.reply(&c, old, "50").await;
    let (new, text, markup) = chat.last();
    assert!(new > old && text.contains("Площадка сменилась") && text.contains("не записана"), "{text}");
    assert!(text.contains(&format!("вы получили на {}", venue("bingx"))) && markup["force_reply"] == json!(true), "{text} {markup}");
    assert_eq!((c.deal().step, c.deal().proceeds), (Step::Halted, Decimal::ZERO), "деньги не записаны");
    // Ответ на новый вопрос: подтверждение о новой площадке, «Да» закрывает сделку.
    chat.reply(&c, new, "50").await;
    let (ask, text, markup) = chat.last();
    assert!(text.contains(&format!("на {} за 50", venue("bingx"))), "{text}");
    let yes = markup["inline_keyboard"][0][0]["callback_data"].as_str().unwrap().to_string();
    chat.press(&c, ask, &yes).await;
    let x = c.deal();
    assert_eq!((x.step, x.proceeds), (Step::Closed, d("50")), "{:?}", chat.calls.lock().unwrap().last());
    assert_eq!(x.human_sales[0].venue, v("bingx"));
}

#[tokio::test]
async fn command_about_the_former_venue_is_refused() {
    let c = halted("621core", "t2CAKE").await;
    let button = |c: &Case| {
        let r = c.core.manual_records().into_iter().find(|r| r.key == "d.t2CAKE").unwrap();
        r.button("sold_man").unwrap().action_with(Some("50"))
    };
    let old = button(&c);
    assert!(matches!(&old, ManualAction::SoldManually { at: Some(at), .. } if *at == v("bsc_dex")), "{old:?}");
    refuse(&c).await;
    let e = c.press(old).await.unwrap_err();
    assert!(e.contains("сменилась") && e.contains("не записана") && e.contains(&venue("bingx")), "{e}");
    let x = c.deal();
    assert_eq!((x.step, x.proceeds, x.human_sales.len()), (Step::Halted, Decimal::ZERO, 0));
    c.press(button(&c)).await.unwrap();
    assert_eq!((c.deal().step, c.deal().human_sales[0].venue.clone()), (Step::Closed, v("bingx")));
}

#[tokio::test]
async fn command_without_a_venue_is_refused() {
    let c = halted("621tab", "t3CAKE").await;
    // Команда вкладки, открытой до обновления: поля at в ней нет.
    let old: ManualAction = serde_json::from_value(json!({ "SoldManually": { "deal_id": "t3CAKE", "usdt": "50" } })).unwrap();
    let e = c.press(old).await.unwrap_err();
    assert!(e.contains("обновите экран") && e.contains(&format!("сейчас площадка {}", venue("bsc_dex"))), "{e}");
    let x = c.deal();
    assert_eq!((x.step, x.proceeds, x.human_sales.len()), (Step::Halted, Decimal::ZERO, 0));
}

#[tokio::test]
async fn sum_for_a_forgotten_question_is_not_ignored() {
    let c = halted("621stale", "t4CAKE").await;
    let before = Chat::new().await;
    before.press(&c, 1, "sold_man:d.t4CAKE").await;
    let (id, question, _) = before.last();
    // Перезапуск: память вопросов пуста.
    let chat = Chat::new().await;
    let sent = |chat: &Chat| chat.calls.lock().unwrap().len();
    chat.say(&c, None, "50").await;
    chat.say(&c, Some((id, "курс 50")), "50").await;
    chat.say(&c, Some((id, &question)), "спасибо").await;
    assert_eq!(sent(&chat), 0, "не ответ суммой на вопрос бота");
    chat.say(&c, Some((id, &question)), "50").await;
    assert!(sent(&chat) == 1 && chat.last().1.contains("Вопрос устарел"), "{:?}", chat.calls.lock().unwrap());
    assert_eq!((c.deal().step, c.deal().proceeds), (Step::Halted, Decimal::ZERO));
}

/// Решение 770: вопрос был о второй валюте, а кнопки с этим кодом у записи больше нет. Сделка жива — бот так и говорит: сумма не записана, а не «уже выполнено».
#[tokio::test]
async fn answer_to_a_button_that_is_gone_is_not_called_done() {
    let c = halted("621gone", "t4CAKE").await;
    let chat = Chat::new().await;
    chat.press(&c, 1, "sold_man:d.t4CAKE").await;
    let (old, ..) = chat.last();
    chat.state.lock().unwrap().prompts.get_mut(&(CHAT, old)).unwrap().code = "sold_man.USDC".into();
    chat.reply(&c, old, "50").await;
    let (_, text, _) = chat.last();
    assert!(text.contains("Вопрос изменился, сумма не записана"), "{text}");
    assert_eq!((c.deal().step, c.deal().proceeds), (Step::Halted, Decimal::ZERO), "деньги не записаны");
}
