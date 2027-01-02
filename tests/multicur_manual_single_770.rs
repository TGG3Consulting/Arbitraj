//! Файл: tests/multicur_manual_single_770.rs
//! Что проверяет: решение 770, П7.3 — у бота без списка валют ручные кнопки пишут человеку и в сделку байт в байт то же, что у прежней сборки (3f590460e): предпросмотр продажи, «Продано вручную»
//! (вопрос, сверка с рынком, запись), «не вернулись» («Перегнать», «Перегнано вручную»), «Беру на себя» и «Вернуть боту», «Продать» в «Балансах». Снимки tests/data/multicur_770/single/manual_*.txt
//! сняты этим же тестом на ней. Кнопка «Продать и перегнать» и запрос цены — multicur_relay_single_770, «Лучшая цена» — multicur_guard_770.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,multicur_guard}_common, arb::core.

mod bot_api_613_common;
mod deod_661_common;
mod exec_range_common;
mod multicur_guard_common;

use std::time::Duration;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::types::*;
use arb::core::{balance_sell_check, ledger};
use arb::secrets::crypto::KdfParams;
use arb::settings::value::Scope;
use bot_api_613_common::Calls;
use deod_661_common::*;
use exec_range_common::{Range, alone, range};
use multicur_guard_common::{levels, same, timeless};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// Стенд: монеты на bingx, на poloniex их не продать — перегона нет; возврат выручки выключен.
async fn stage(name: &str, here: &[(&str, &str)]) -> Range {
    let r = range(&format!("770h-{name}"), "0.0001", "poloniex", 1).await;
    r.way.cuts.lock().unwrap().clear();
    *r.s.bingx.0.bids.lock().unwrap() = levels(here);
    *r.s.dex.0.bids.lock().unwrap() = levels(&[("0.0001", "1000000")]);
    r.s.set("dex.net_currency", Some("bsc_dex"), json!("USDT")).await;
    r.settled().await;
    r
}

async fn halted(r: &Range, mut x: Deal) {
    x.step = Step::Halted;
    *r.s.bingx.0.coin.lock().unwrap() = x.qty;
    ledger::save(&r.s.core, &x).await;
}

async fn press(r: &Range, action: ManualAction) -> String {
    let cmd = ManualCommand { action, source: CommandSource::Ui, by: Some("тест".into()), at: chrono::Utc::now() };
    format!("{:?}", r.s.core.command(cmd).await)
}

/// Записи экрана «Ручное управление» с кнопками, вопросами и причинами.
fn records(r: &Range) -> Vec<String> {
    let all: Value = serde_json::to_value(r.s.core.manual_records()).unwrap();
    all.as_array().unwrap().iter().map(|x| format!("запись: {}", timeless(x))).collect()
}

/// Сделка словами: хронология, шаг, деньги, возврат, ввод человека.
fn shown(r: &Range, id: &str) -> Vec<String> {
    let x = r.s.saved(id);
    // День сделки — без даты.
    let today = chrono::Utc::now().date_naive();
    let days = [today.to_string(), today.pred_opt().unwrap().to_string()];
    let mut t: Vec<String> = x.timeline.iter().map(|l| days.iter().fold(l.1.clone(), |t, day| t.replace(day.as_str(), "<день>"))).collect();
    t.push(format!("шаг {:?}, место {}, монет {}, вложено {}, выручка {}, затраты {}", x.step, x.at.0, x.qty, x.invested, x.proceeds, x.spent));
    t.push(format!("возврат {}, ввод {}", timeless(&x.usdt_return), timeless(&x.human_sales)));
    t.push(format!("выводы {:?}, ордера {:?}", r.sent(), r.s.orders()));
    t
}

async fn until(r: &Range, id: &str, ok: impl Fn(&Deal) -> bool) {
    for _ in 0..1000 {
        if ok(&r.s.saved(id)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались: {:#?}", shown(r, id));
}

/// Сети USDT у бирж стенда: по ним считается возврат.
fn cash_nets(r: &Range) {
    let mut all = r.s.core.inner.networks.write().unwrap();
    for rows in all.values_mut() {
        let mut more: Vec<_> = rows.iter().filter(|i| i.asset.ticker == COIN).cloned().collect();
        more.iter_mut().for_each(|i| (i.asset.ticker, i.withdraw_fee, i.withdraw_min) = ("USDT".into(), Some(d("0.3")), Some(d("5"))));
        std::sync::Arc::make_mut(rows).extend(more);
    }
}

/// Извещения «не вернулись» уходят на локальный сервер вместо api.telegram.org. Возвращает его запросы.
async fn telegram(r: &Range) -> Calls {
    let (url, calls) = bot_api_613_common::bot_api().await;
    let deps = &r.s.core.inner.deps;
    for (name, scope, val) in [
        ("notify.telegram_api_url", Scope::Global, json!(url)),
        ("notify.telegram_chat", Scope::Global, json!("100")),
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("notify.event.enabled", Scope::Event("usdt.not_returned".into()), json!(true)),
    ] {
        deps.settings.set(name, scope, Some(val), "тест").await.unwrap();
    }
    let word = || Zeroizing::new("пароль теста".to_string());
    let kdf = || KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
    deps.notifier.vault.create(word(), kdf()).await.unwrap();
    let token = Some(Zeroizing::new("1:t".to_string()));
    deps.notifier.vault.change(word(), arb::secrets::TELEGRAM_BOT_TOKEN, token, kdf()).await.unwrap();
    r.settled().await;
    calls
}

/// Извещение целиком, с кнопками, если они есть.
async fn told(calls: &Calls) -> String {
    let find = || calls.lock().unwrap().iter().find(|(m, p)| m == "sendMessage" && p.to_string().contains("не вернулись")).map(|(_, p)| p.to_string());
    for _ in 0..500 {
        if let Some(t) = find() {
            return format!("Telegram: {t}");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("извещения нет: {:?}", calls.lock().unwrap());
}

/// Предпросмотр: всё дороже покупки; хвост дешевле; глубины не на всё; с возвратом и без; после прежней продажи; монета на DEX.
#[test]
fn preview_says_the_same() {
    alone(async {
        let mut t = vec![];
        let books: [(&str, &[(&str, &str)]); 3] =
            [("дороже", &[("0.0120", "500000")]), ("хвост", &[("0.0120", "4000"), ("0.0070", "500000")]), ("мелко", &[("0.0120", "4000")])];
        for (name, book) in books {
            let r = stage(&format!("look-{}", t.len()), book).await;
            halted(&r, deal("770-P1", "9000", "90")).await;
            cash_nets(&r);
            for with_return in [false, true] {
                t.push(format!("== {name}, с возвратом {with_return}: {:?}", r.s.core.manual_sale_preview("d.770-P1", with_return).await));
            }
        }
        let r = stage("look-rest", &[("0.0120", "4000"), ("0.0070", "500000")]).await;
        halted(&r, rest("770-P2", "9000", "73216.39", "700")).await;
        t.push(format!("== остаток: {:?}", r.s.core.manual_sale_preview("d.770-P2", false).await));
        let r = stage("look-dex", &[("0.0120", "4000")]).await;
        *r.s.dex.0.bids.lock().unwrap() = levels(&[("0.0110", "1000000")]);
        *r.s.dex.0.coin.lock().unwrap() = d("9000");
        let mut x = deal("770-P3", "9000", "90");
        x.at = v("bsc_dex");
        halted(&r, x).await;
        t.push(format!("== DEX: {:?}", r.s.core.manual_sale_preview("d.770-P3", false).await));
        same("manual_preview", &t);
    });
}

/// «Продано вручную»: вопрос и кнопки; сверка — в пределах, выше рынка, рынка нет, не задана; ввод 0; бот продал часть сам.
#[test]
fn sold_by_hand_is_booked_the_same() {
    alone(async {
        let mut t = vec![];
        for (name, pct, book, got) in [
            ("в пределах", Some("20"), "0.0100", "91"),
            ("выше рынка", Some("20"), "0.0100", "300"),
            ("рынка нет", Some("20"), "", "91"),
            ("проверки нет", None, "0.0100", "300"),
            ("ноль", Some("20"), "0.0100", "0"),
        ] {
            let one = [(book, "500000")];
            let rows: &[(&str, &str)] = if book.is_empty() { &[] } else { &one };
            let r = stage(&format!("sold-{}", t.len()), rows).await;
            if let Some(pct) = pct {
                r.s.set("manual.sold_max_over_pct", None, json!(pct)).await;
                r.settled().await;
            }
            let x = if name == "ноль" { rest("770-P1", "9000", "73216.39", "700") } else { deal("770-P1", "9000", "90") };
            halted(&r, x).await;
            t.push(format!("== {name}"));
            t.extend(records(&r));
            t.push(press(&r, made(json!({ "SoldManually": { "deal_id": "770-P1", "usdt": got, "at": "bingx" } }))).await);
            t.extend(shown(&r, "770-P1"));
        }
        same("manual_sold", &t);
    });
}

/// «Не вернулись»: запись с кнопками, когда перевод не уходил и когда мог уйти; «Перегнано вручную» с суммой, с «-» и с лишним; «Перегнать» — и у записи до решения 587,
/// чья часть больше выручки бота: сумму уменьшают молча. Отказ попытки уходит человеку в Telegram.
#[test]
fn money_that_did_not_return_is_asked_the_same() {
    alone(async {
        let mut t = vec![];
        for (name, maybe, answer) in [("сумма", false, Some("88")), ("не знает", false, Some("-")), ("больше части", false, Some("95")), ("мог уйти", true, None), ("перегнать", false, None), ("старая запись", false, None)] {
            let r = stage(&format!("cash-{}", t.len()), &[("0.0100", "500000")]).await;
            let mut x = deal("770-P1", "9000", "70");
            let mut sale = x.buy.clone().unwrap();
            (sale.request.side, sale.request.venue, sale.avg_price, sale.venue_ref) = (Side::Sell, v("bingx"), d("0.01"), "стенд-продажа".into());
            x.sells.push(sale);
            (x.step, x.qty, x.proceeds) = (Step::Closed, d("0"), d("90"));
            let why = "перегон не состоялся: вывод закрыт".to_string();
            let old = name == "старая запись";
            x.usdt_return_skip = old.then(|| "bingx".to_string());
            let amount = d(if old { "150" } else { "90" });
            x.usdt_return = Some(UsdtReturn::NotReturned { result_at_failure: None, amount, at: v("bingx"), why, maybe_sent: Some(maybe), cur: None, no: None });
            let calls = if matches!(name, "перегнать" | "старая запись") { Some(telegram(&r).await) } else { None };
            ledger::save(&r.s.core, &x).await;
            t.push(format!("== {name}"));
            t.extend(records(&r));
            let deal_id = "770-P1".to_string();
            t.push(match answer {
                Some(usdt) => press(&r, ManualAction::UsdtReturnedManually { deal_id, usdt: Some(usdt.into()) }).await,
                None => press(&r, serde_json::from_value(json!({ "UsdtRetry": { "deal_id": deal_id } })).unwrap()).await,
            });
            if let Some(calls) = &calls {
                // Сети USDT у стенда нет: попытка кончается отказом, запись — снова на экране.
                let back = |x: &Deal| matches!(&x.usdt_return, Some(UsdtReturn::NotReturned { why, .. }) if why.contains("«Перегнать»"));
                until(&r, "770-P1", back).await;
                t.push(told(calls).await);
            }
            t.extend(shown(&r, "770-P1"));
            t.extend(records(&r));
        }
        same("manual_cash", &t);
    });
}

/// «Беру на себя» по алерту и «Вернуть боту»: запись монет, доля вложенного, продажа.
#[test]
fn coins_go_to_the_human_and_back_the_same() {
    alone(async {
        let r = stage("back", &[("0.0050", "500000")]).await;
        *r.s.bingx.0.coin.lock().unwrap() = d("9000");
        let mut x = deal("770-P1", "9000", "90");
        x.step = Step::Stuck;
        ledger::save(&r.s.core, &x).await;
        arb::core::stuck::handle_as_is(&r.s.core, x, arb::core::stuck_reason::StuckReason::Unprofitable).await;
        let first = |what: &str| r.s.core.manual()[what][0].clone();
        let alert = first("alerts")["id"].as_str().expect("алерт").to_string();
        let mut t = vec![press(&r, ManualAction::TakeOver { alert_id: alert }).await];
        t.extend(shown(&r, "770-P1"));
        let holding = first("holdings");
        let id = holding["id"].as_str().expect("монеты человека").to_string();
        t.push(format!("монеты: {} {}", holding["qty"], holding["venue"]));
        // Часть монет человек уже продал сам: вернётся доля.
        *r.s.bingx.0.coin.lock().unwrap() = d("4500");
        *r.s.bingx.0.bids.lock().unwrap() = levels(&[("0.0200", "500000")]);
        t.push(press(&r, ManualAction::ReturnToBot { holding_id: id }).await);
        until(&r, "770-P1r", |x| matches!(x.step, Step::Closed | Step::Halted)).await;
        t.extend(shown(&r, "770-P1r"));
        same("manual_back", &t);
    });
}

/// Команда из JSON, как её шлёт экран: прежняя сборка новых полей не знает.
fn made(x: Value) -> ManualAction {
    serde_json::from_value(x).unwrap()
}

/// Итоги кнопок продажи, как их читает человек.
async fn outcomes(r: &Range) -> Vec<String> {
    let log = r.s.core.inner.deps.journal.list(1000, None).await.unwrap();
    log.iter().filter(|x| x.kind == "core.manual_sale").map(|x| format!("итог кнопки: {}", x.message)).collect()
}

/// Возврат выручки включён. «Продано вручную», когда часть бот уже продал сам: вопрос, ответ и сделка — сети USDT у бирж есть и нет; «Продать сейчас»: отказ без стакана и продажа с возвратом;
/// алерт и монеты «Беру на себя» — со всеми кнопками.
#[test]
fn buttons_with_the_return_say_the_same() {
    alone(async {
        let mut t = vec![];
        for nets in [true, false] {
            let r = stage(&format!("with-{nets}"), &[("0.0100", "500000")]).await;
            r.s.set("usdt_return.mode", None, json!("per_trade")).await;
            r.settled().await;
            if nets {
                cash_nets(&r);
            }
            let mut x = deal("770-P1", "9000", "90");
            let mut sale = x.buy.clone().unwrap();
            (sale.request.side, sale.request.venue, sale.avg_price, sale.filled_qty, sale.venue_ref) = (Side::Sell, v("bingx"), d("0.01"), d("4000"), "стенд-продажа".into());
            x.sells.push(sale);
            (x.qty, x.proceeds) = (d("5000"), d("40"));
            halted(&r, x).await;
            t.push(format!("== бот продал часть, сети USDT {nets}"));
            t.extend(records(&r));
            t.push(press(&r, made(json!({ "SoldManually": { "deal_id": "770-P1", "usdt": "49", "at": "bingx" } }))).await);
            let x = r.s.saved("770-P1");
            t.push(format!("шаг {:?}, выручка {}, затраты {}, итог {:?}, ввод {}", x.step, x.proceeds, x.spent, x.result_usd, timeless(&x.human_sales)));
        }
        for (name, book) in [("отказ", ""), ("продано", "0.0100")] {
            let one = [(book, "500000")];
            let rows: &[(&str, &str)] = if book.is_empty() { &[] } else { &one };
            let r = stage(&format!("press-{}", t.len()), rows).await;
            r.s.set("usdt_return.mode", None, json!("per_trade")).await;
            r.settled().await;
            halted(&r, deal("770-P1", "9000", "90")).await;
            t.push(format!("== {name}"));
            t.push(press(&r, made(json!({ "SellHalted": { "deal_id": "770-P1" } }))).await);
            for _ in 0..1000 {
                if !outcomes(&r).await.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            t.extend(outcomes(&r).await);
            if name == "отказ" {
                t.extend(records(&r));
                t.extend(shown(&r, "770-P1"));
            }
        }
        let r = stage("alert", &[("0.0050", "500000")]).await;
        *r.s.bingx.0.coin.lock().unwrap() = d("9000");
        let mut x = deal("770-P1", "9000", "90");
        x.step = Step::Stuck;
        ledger::save(&r.s.core, &x).await;
        arb::core::stuck::handle_as_is(&r.s.core, x, arb::core::stuck_reason::StuckReason::Unprofitable).await;
        // ID записей случайны.
        let id = |what: &str| r.s.core.manual()[what][0]["id"].as_str().expect("запись").to_string();
        let alert = id("alerts");
        t.push("== алерт".into());
        t.extend(records(&r).iter().map(|x| x.replace(&alert, "<id>")));
        press(&r, ManualAction::TakeOver { alert_id: alert }).await;
        t.push("== беру на себя".into());
        let holding = id("holdings");
        t.extend(records(&r).iter().map(|x| x.replace(&holding, "<id>")));
        for (name, book) in [("цена есть", "0.0100"), ("стакана нет", "")] {
            let one = [(book, "500000")];
            let rows: &[(&str, &str)] = if book.is_empty() { &[] } else { &one };
            t.push(format!("== вопросы, {name}"));
            t.extend(questions(rows, name == "цена есть").await);
        }
        // «Когда» и «Взяты» — с датой: снимок живёт дольше дня.
        let today = chrono::Utc::now().date_naive();
        let days = [today.to_string(), today.pred_opt().unwrap().to_string()];
        let t: Vec<String> = t.into_iter().map(|l| days.iter().fold(l, |l, day| l.replace(day.as_str(), "<день>"))).collect();
        same("manual_button", &t);
    });
}

/// Оценка перед кнопкой продажи: ответ экрану байт в байт; вопрос в Telegram — текст и кнопки; «Отмена» и, если `sells`, «Да».
async fn questions(book: &[(&str, &str)], sells: bool) -> Vec<String> {
    use arb::notify::press::Ctx;
    let r = stage(&format!("ask-{sells}"), book).await;
    cash_nets(&r);
    halted(&r, deal("770-P1", "9000", "90")).await;
    let deps = &r.s.core.inner.deps;
    let st = arb::api::state::AppState {
        db: deps.db.clone(),
        settings: deps.settings.clone(),
        journal: deps.journal.clone(),
        registry: deps.gw.clone(),
        vault: deps.notifier.vault.clone(),
        notifier: deps.notifier.clone(),
        http: deps.notifier.http.clone(),
        changes: deps.changes.clone(),
        journal_live: tokio::sync::broadcast::channel(4).0,
        core: r.s.core.clone(),
        secrets_wake: std::sync::Arc::new(tokio::sync::Notify::new()),
    };
    let mut t = vec![];
    for action in [json!({ "SellHalted": { "deal_id": "770-P1" } }), json!({ "SellHaltedReturn": { "deal_id": "770-P1" } }), json!({ "TakeOver": { "alert_id": "нет" } })] {
        let body = serde_json::from_value(json!({ "action": action })).unwrap();
        let answer = arb::api::control::sale_preview(axum::extract::State(st.clone()), axum::Json(body)).await;
        t.push(format!("экран: {}", serde_json::to_string(&answer.0).unwrap()));
    }
    let (url, calls) = bot_api_613_common::bot_api().await;
    deps.settings.set("notify.telegram_chat", Scope::Global, Some(json!("100")), "тест").await.unwrap();
    let tg = arb::notify::telegram::Telegram::new(reqwest::Client::new(), &url, Zeroizing::new("1:t".into()), Duration::from_secs(5));
    let (state, ctl) = (Default::default(), Default::default());
    let ctx = Ctx { tg: &tg, chat: "100", role: arb::notify::roles::Role::General, bot: "bot", core: &r.s.core, journal: &deps.journal, settings: &deps.settings, state: &state, ctl: &ctl };
    let press = |id: usize, data: String, text: String| {
        let from = json!({ "id": 7, "first_name": "Человек" });
        let q = json!({ "id": "q", "data": data, "from": from, "message": { "message_id": id, "date": 1, "chat": { "id": 100 }, "text": text } });
        ctx.handle(serde_json::from_value(q).unwrap())
    };
    for (code, answer) in [("sell_ret", 1), ("sell_now", 0)] {
        let was = calls.lock().unwrap().len();
        press(1, format!("{code}:d.770-P1"), "запись".into()).await;
        let find = || calls.lock().unwrap().iter().enumerate().skip(was).find(|(_, (m, _))| m == "sendMessage").map(|(i, (_, p))| (i + 1, p.clone()));
        let mut asked = None;
        for _ in 0..500 {
            asked = find();
            if asked.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (id, p) = asked.expect("вопрос есть");
        let button = p["reply_markup"]["inline_keyboard"][0][answer]["callback_data"].as_str().unwrap().to_string();
        let number = button[2..].to_string();
        if answer == 1 || sells {
            press(id, button, p["text"].as_str().unwrap().into()).await;
        }
        // Номер вопроса считается от времени запуска.
        let plain = |p: &Value| p.to_string().replace(&number, "<номер>");
        t.extend(calls.lock().unwrap().iter().skip(was).map(|(m, p)| format!("Telegram {m}: {}", plain(p))));
    }
    if sells {
        until(&r, "770-P1", |x| x.step == Step::Closed).await;
    }
    t
}

/// «Продать» в «Балансах»: какой ордер и когда кнопки нет.
#[test]
fn balance_button_asks_the_same() {
    alone(async {
        let r = stage("balance", &[("0.0100", "4000"), ("0.0090", "5000")]).await;
        let core = &r.s.core;
        {
            let book = r.s.bingx.full(&asset(), Side::Sell).book;
            core.inner.market.write().unwrap().apply(arb::gateway::events::MarketEvent::Book(book));
        }
        let gw = core.inner.deps.gw.get(&v("bingx")).await.unwrap();
        let mut t = vec![format!("валюта {:?}", balance_sell_check::quote_of(core, &v("bingx")))];
        for qty in ["3000", "9000", "10000"] {
            let ask = balance_sell_check::request(core, &v("bingx"), &asset(), d(qty), "b1");
            t.push(format!("{qty}: {:?}", ask.map(|x| (x.qty, x.worst_price, x.side, x.exit_position))));
        }
        for ticker in ["USDT", "USDC", COIN] {
            for free in [Decimal::ZERO, d("9000")] {
                t.push(format!("{ticker}, свободно {free}: {:?}", balance_sell_check::state(core, gw.as_ref(), "Спот", ticker, free).await));
            }
        }
        halted(&r, deal("770-P1", "9000", "90")).await;
        t.push(format!("монета в сделке: {:?}", balance_sell_check::busy(core, &v("bingx"), &[asset()])));
        same("manual_balance", &t);
    });
}
