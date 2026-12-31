//! Файл: tests/multicur_swap_fail_770.rs
//! Что проверяет: решение 770, П6.2, проект 6.5 — отказ на каждом шаге обмена: новый ордер ставит событие, а не таймер, и только после точного отказа; пока его нет,
//! второго ордера нет. Причина видна в записи. Другие сделки идут.
//! Проверка механизма, не запись: биржа и числа составлены.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_swap,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod t533_common;

use std::time::Duration;

use arb::core::cash_return_state::converting::WaitFor;
use arb::core::cash_return_state::{Swap, UsdtReturn};
use arb::core::{Core, cash_swap};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use multicur_money_common::{d, keep};
use multicur_net_common::big;
use multicur_swap_common::*;
use serde_json::json;
use t533_common::{set, v};

/// Обмен 100 USDC → USDT, деньги на счёте есть.
async fn hundred(name: &str, acts: &[Act]) -> (Core, Bank) {
    let (core, bank) = stand(name).await;
    bank.put("USDC", "100");
    bank.act(acts);
    keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
    cash_swap::start(&core, "a1", &mexc());
    (core, bank)
}

async fn over(core: &Core) {
    until("обмен", core, || back(core, "a1").swap().is_none()).await;
}

fn waits(core: &Core, wait: WaitFor) -> bool {
    matches!(back(core, "a1").swap().map(|c| c.step), Some(Swap::Refused { wait: w, .. }) if w == wait)
}

/// Точный отказ биржи: какого события ждём, и кто его приносит. До него ордер один, после — второй, с новым ID.
#[test]
fn refusal_waits_for_its_event() {
    big(async {
        type Kick = fn(&Core, &Bank);
        let money: Kick = |core, _| core.inner.swaps.money(&v("mexc"), "USDC");
        let all: [(ErrorCode, WaitFor, Kick); 4] = [
            (ErrorCode::InsufficientBalance, WaitFor::Money, money),
            (ErrorCode::PriceOutOfRange, WaitFor::Frame, |core, bank| {
                bank.st().bids = vec![("0.9998", "1000")];
                core.inner.swaps.frame(&v("mexc"));
            }),
            (ErrorCode::OrderRejected, WaitFor::Rules, |core, _| core.inner.swaps.pairs()),
            (ErrorCode::InvalidCredentials, WaitFor::Secrets, |core, _| core.secrets_changed()),
        ];
        for (code, wait, kick) in all {
            let (core, bank) = paused(&format!("770-fail-{code:?}"), 60_000, &[Act::No { code, unsent: false }], &[]).await;
            until("отказ", &core, || waits(&core, wait)).await;
            a_while().await;
            assert_eq!(bank.sent().len(), 1, "{code:?}: без события ордера нет");
            // Чужое событие не будит.
            core.inner.swaps.money(&v("mexc"), "USDT");
            core.inner.swaps.money(&v("bingx"), "USDC");
            a_while().await;
            assert_eq!(bank.sent().len(), 1, "{code:?}: событие не его");
            kick(&core, &bank);
            over(&core).await;
            let orders = bank.st().orders.clone();
            assert_eq!(orders.len(), 2, "{code:?}");
            assert_ne!(orders[0].1.client_id, orders[1].1.client_id, "{code:?}: новый ID");
        }
    });
}

/// Лимит запросов: повтор — после паузы биржи, сам.
#[test]
fn limit_waits_for_the_pause() {
    big(async {
        let (core, bank) = hundred("770-fail-limit", &[Act::No { code: ErrorCode::RateLimited, unsent: false }]).await;
        over(&core).await;
        assert_eq!(bank.sent().len(), 2);
    });
}

/// Отказ до отправки: ордера не было — новый с новым ID, поиска и человека нет.
#[test]
fn unsent_order_is_placed_again() {
    big(async {
        for code in [ErrorCode::OrderRejected, ErrorCode::Unreachable, ErrorCode::RateLimited] {
            let (core, bank) = hundred(&format!("770-fail-unsent-{code:?}"), &[Act::No { code, unsent: true }]).await;
            over(&core).await;
            let asked = bank.st().asked;
            assert_eq!((bank.sent().len(), asked[0], asked[1]), (1, 0, 0), "{code:?}");
        }
    });
}

/// Неясный ответ и «такой ID уже есть» — не отказ: ордер ищут, второго нет.
#[test]
fn unclear_answer_is_searched() {
    big(async {
        for code in [ErrorCode::DuplicateOrderId, ErrorCode::OutcomeUnknown, ErrorCode::Timeout, ErrorCode::BadResponse, ErrorCode::OrderNotFilled, ErrorCode::Internal] {
            let (core, bank) = hundred(&format!("770-fail-unclear-{code:?}"), &[Act::No { code, unsent: false }]).await;
            until("поиск", &core, || bank.st().asked[1] > 3).await;
            assert_eq!(bank.sent().len(), 1, "{code:?}");
            assert!(matches!(step(&core, "a1"), Swap::Sent { ask: Some(_), .. }), "{code:?}: человек позван");
        }
    });
}

/// Пары у биржи нет — человек; пара остановлена — ждём; справочника ещё нет — ждём молча. Появилась — обмен идёт сам.
#[test]
fn pair_comes_back() {
    big(async {
        for (name, all) in [("gone", vec![]), ("closed", vec![{ let mut p = rules("0.1", "5"); p.api_sell = false; p }])] {
            let (core, bank) = stand(&format!("770-fail-pair-{name}")).await;
            bank.put("USDC", "100");
            pairs(&core, "mexc", all);
            keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
            cash_swap::start(&core, "a1", &mexc());
            until("пары нет", &core, || match step(&core, "a1") {
                Swap::Human { maybe_sent: false, .. } => name == "gone",
                Swap::Refused { wait: WaitFor::Pair, .. } => name == "closed",
                _ => false,
            })
            .await;
            assert_eq!(back(&core, "a1").human().is_some(), name == "gone");
            pairs(&core, "mexc", vec![rules("0.1", "5")]);
            over(&core).await;
            assert_eq!(bank.sent().len(), 1, "{name}");
        }
    });
}

/// Сумма меньше минимума ордера: биржу не спрашивают; правила сменились — обмен прошёл.
#[test]
fn small_sum_waits_for_the_rules() {
    big(async {
        let (core, bank) = stand("770-fail-small").await;
        bank.put("USDC", "100");
        pairs(&core, "mexc", vec![rules("0.1", "500")]);
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("мало", &core, || waits(&core, WaitFor::Rules)).await;
        assert_eq!((bank.sent().len(), bank.st().asked[2]), (0, 0));
        pairs(&core, "mexc", vec![rules("0.1", "5")]);
        over(&core).await;
    });
}

/// Обмен 100 USDC на бирже с такой паузой после лимита.
async fn paused(name: &str, pause_ms: u64, acts: &[Act], next: &[&'static str]) -> (Core, Bank) {
    let (core, bank) = stand(name).await;
    set(&core, "venue.rate_limit_pause_ms", Scope::Venue("mexc".into()), json!(pause_ms)).await;
    bank.put("USDC", "100");
    bank.act(acts);
    bank.st().next_bids = next.iter().copied().collect();
    keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
    cash_swap::start(&core, "a1", &mexc());
    (core, bank)
}

/// Кадры пары столько времени: ждущий обмен смотрит стакан на каждом.
async fn frames(core: &Core, ms: u64) {
    for _ in 0..ms / 20 {
        core.inner.swaps.frame(&v("mexc"));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Ноль исполнения — не отказ: следующий ордер — по следующему кадру, без настроек повтора возврата. Со второго нуля подряд — не чаще ордера на цену за паузу биржи, и
/// человеку сказано один раз.
#[test]
fn zero_fill_tries_again_without_settings() {
    big(async {
        let (core, bank) = paused("770-fail-zero", 1_500, &vec![Act::Part("0"); 4], &[]).await;
        until("второй ноль", &core, || bank.sent().len() == 2).await;
        frames(&core, 700).await;
        assert_eq!((bank.sent().len(), calls(&core).await.0), (2, 1), "цена та же — кадры новых ордеров не ставят");
        assert!(matches!(step(&core, "a1"), Swap::Ready { why: Some(w) } if w.contains("без исполнения")));
        // Другая лучшая цена — сразу, но один раз: нули идут подряд.
        bank.st().bids = vec![("0.9998", "1000")];
        core.inner.swaps.frame(&v("mexc"));
        until("другая цена", &core, || bank.sent().len() == 3).await;
        let at: Vec<_> = bank.st().orders.iter().map(|x| x.0).collect();
        assert!(at[2] - at[1] < chrono::TimeDelta::milliseconds(1_500), "{at:?}");
        frames(&core, 700).await;
        assert_eq!((bank.sent().len(), calls(&core).await.0), (3, 1), "человеку — один раз");
        // Цена стоит, а пауза кончилась: ещё ордер, потом следующая пауза.
        until("конец паузы", &core, || bank.sent().len() == 4).await;
        over(&core).await;
        assert_eq!(bank.sent(), [d("100"); 5]);
    });
}

/// Лучшая цена скачет между двумя, и каждый ордер исполняет ноль: предел действует так же, человек знает.
#[test]
fn jumping_price_does_not_pass_the_limit() {
    big(async {
        let jumps = ["0.9998", "0.9999", "0.9998", "0.9999", "0.9998", "0.9999"];
        let (core, bank) = paused("770-fail-jump", 1_500, &vec![Act::Part("0"); 3], &jumps).await;
        until("второй ноль", &core, || bank.sent().len() == 2).await;
        frames(&core, 700).await;
        assert_eq!((bank.sent().len(), calls(&core).await.0), (2, 1), "обе цены закрыты");
        until("конец паузы", &core, || bank.sent().len() == 3).await;
        frames(&core, 700).await;
        assert_eq!((bank.sent().len(), calls(&core).await.0), (3, 1), "и дальше — один ордер за паузу");
        over(&core).await;
    });
}

/// Исполнение начинает счёт с начала: следующий ноль — снова первый, а о новых нулях подряд человеку скажут снова.
#[test]
fn fill_starts_the_count_again() {
    big(async {
        let acts = ["0", "0", "10", "0", "0"].map(Act::Part);
        let (core, bank) = paused("770-fail-count", 700, &acts, &[]).await;
        until("исполнение и два нуля", &core, || bank.sent().len() == 5).await;
        let at = |i: usize| bank.st().orders[i].0;
        assert!(at(2) - at(1) >= chrono::TimeDelta::milliseconds(650), "пауза биржи");
        assert!(at(4) - at(2) < chrono::TimeDelta::milliseconds(650), "цена открыта сразу: {}", at(4) - at(2));
        over(&core).await;
        assert_eq!((bank.sent().len(), calls(&core).await.0), (6, 2));
    });
}

/// Лучшая цена стоит, а биржа её отвергает: до конца паузы ордеров нет, потом — снова один. Второй отказ подряд — человеку, один раз. Коридор сдвинулся — обмен прошёл.
#[test]
fn refused_price_is_tried_after_the_pause() {
    big(async {
        let no = Act::No { code: ErrorCode::PriceOutOfRange, unsent: false };
        let (core, bank) = paused("770-fail-back", 700, &[no.clone(), no.clone(), no], &[]).await;
        until("первый отказ", &core, || waits(&core, WaitFor::Frame)).await;
        frames(&core, 400).await;
        assert_eq!((bank.sent().len(), calls(&core).await.0), (1, 0), "цена та же");
        until("обмен", &core, || {
            core.inner.swaps.frame(&v("mexc"));
            back(&core, "a1").swap().is_none()
        })
        .await;
        assert_eq!((bank.sent().len(), calls(&core).await.0), (4, 1));
        let at: Vec<_> = bank.st().orders.iter().map(|x| x.0).collect();
        assert!(at.windows(2).all(|w| w[1] - w[0] >= chrono::TimeDelta::milliseconds(700)), "{at:?}");
    });
}

/// Цена не проходит правила биржи ещё до отправки: на кадры остаток не читают — раз за паузу; человеку сказано один раз.
#[test]
fn price_rule_before_sending_is_not_asked_each_frame() {
    big(async {
        let (core, bank) = stand("770-fail-prepare").await;
        set(&core, "venue.rate_limit_pause_ms", Scope::Venue("mexc".into()), json!(500)).await;
        bank.put("USDC", "100");
        bank.st().prepare_no = Some(ErrorCode::PriceOutOfRange);
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        frames(&core, 1_300).await;
        let reads = bank.st().asked[2];
        assert!((2..=3).contains(&reads), "остаток прочитан {reads} раз");
        assert_eq!((bank.sent().len(), calls(&core).await.0), (0, 1));
        bank.st().prepare_no = None;
        over(&core).await;
        assert_eq!(bank.sent().len(), 1);
    });
}

/// Перезапуск посреди нулей: счёт — с начала, но предел тот же; деньги сделки целы, обмен доходит до конца.
#[test]
fn restart_among_zeros_keeps_the_limit() {
    big(async {
        let (core, bank) = paused("770-fail-zero-restart", 1_500, &vec![Act::Part("0"); 4], &[]).await;
        until("второй ноль", &core, || bank.sent().len() == 2).await;
        until("записано", &core, || matches!(step(&core, "a1"), Swap::Ready { why: Some(w) } if w.contains("без исполнения"))).await;
        a_while().await;
        core.inner.deals.lock().unwrap().clear();
        let next = Core::start(core.inner.deps.clone()).await;
        *next.inner.kinds.write().unwrap() = core.inner.kinds.read().unwrap().clone();
        pairs(&next, "mexc", vec![rules("0.1", "5")]);
        until("ещё два", &next, || bank.sent().len() == 4).await;
        frames(&next, 700).await;
        assert_eq!(bank.sent().len(), 4);
        over(&next).await;
        assert_eq!((bank.sent(), back(&next, "a1").amount()), (vec![d("100"); 5], d("99.99")));
    });
}

/// Отвечает защита сайта (HTTP 403 без кода): повтор — после паузы биржи, а на втором подряд — человеку, один раз. Другой ответ биржи между ними — счёт с начала.
#[test]
fn site_wall_is_told_to_the_person() {
    big(async {
        let limit = Act::No { code: ErrorCode::RateLimited, unsent: false };
        for (name, acts, told) in [("row", [Act::Wall, Act::Wall, Act::Wall], 1), ("apart", [Act::Wall, limit, Act::Wall], 0)] {
            let (core, bank) = paused(&format!("770-fail-wall-{name}"), 20, &acts, &[]).await;
            over(&core).await;
            let (n, text) = calls(&core).await;
            assert_eq!((bank.sent().len(), n), (4, told), "{name}: {text}");
            assert_eq!(text.contains("проверьте ключ и доступ с IP сервера"), told == 1, "{text}");
        }
    });
}

/// Защита сайта отвечает на чтение остатка: до ордера дело не доходит, а человек узнаёт — и когда первый 403 был на ордер.
#[test]
fn site_wall_on_balance_is_told_too() {
    big(async {
        for (first, code) in [(false, ErrorCode::InsufficientPermissions), (false, ErrorCode::BadResponse), (true, ErrorCode::InsufficientPermissions)] {
            let acts: &[Act] = if first { &[Act::Wall] } else { &[] };
            let (core, bank) = stand(&format!("770-fail-wall-read-{first}-{code:?}")).await;
            set(&core, "venue.rate_limit_pause_ms", Scope::Venue("mexc".into()), json!(500)).await;
            // Второй раз остаток читают раз в минуту: 403 на него — один.
            set(&core, "venue.order_poll_ms", Scope::Venue("mexc".into()), json!(if first { 60_000 } else { 20 })).await;
            bank.put("USDC", "100");
            bank.act(acts);
            bank.st().balance_wall = Some(code).filter(|_| !first);
            keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
            cash_swap::start(&core, "a1", &mexc());
            if first {
                until("403 на ордер", &core, || bank.sent().len() == 1).await;
                bank.st().balance_wall = Some(code);
            }
            let reads = if first { 2 } else { 5 };
            until("403 на остаток", &core, || bank.st().asked[2] >= reads).await;
            a_while().await;
            let (n, text) = calls(&core).await;
            assert!(n == 1 && text.contains("доступ с IP сервера"), "{first}: {n} {text}");
            bank.st().balance_wall = None;
            core.secrets_changed();
            over(&core).await;
            assert_eq!(calls(&core).await.0, 1);
        }
    });
}

/// Своя пауза адаптера: в причине каждый раз другое число. Опросов много, а в базу сделка пишется один раз.
#[test]
fn same_reason_is_saved_once() {
    big(async {
        let (core, bank) = stand("770-fail-saves").await;
        bank.put("USDC", "100");
        bank.st().balance_pause = true;
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        let sql = "CREATE TABLE saves_770(n INTEGER);
            CREATE TRIGGER saves_770 BEFORE INSERT ON core_state WHEN NEW.id = 'a1' BEGIN INSERT INTO saves_770 VALUES (1); END;";
        let ledger = core.inner.deps.db.ledger();
        ledger.write(move |c| c.execute_batch(sql)).await.unwrap();
        cash_swap::start(&core, "a1", &mexc());
        until("опросы", &core, || bank.st().asked[2] >= 10).await;
        let saves = ledger.write(|c| c.query_row("SELECT count(*) FROM saves_770", [], |r| r.get::<_, i64>(0))).await.unwrap();
        assert_eq!(saves, 1);
        assert!(matches!(step(&core, "a1"), Swap::Ready { why: Some(w) } if w.contains("пауза")));
        bank.st().balance_pause = false;
        over(&core).await;
    });
}

/// Отказ по цене, исполнение, снова отказ: подряд их не было — человека не зовут.
#[test]
fn fill_between_refusals_starts_their_count() {
    big(async {
        let no = Act::No { code: ErrorCode::PriceOutOfRange, unsent: false };
        let (core, bank) = paused("770-fail-off", 100, &[no.clone(), Act::Part("40"), no], &[]).await;
        over(&core).await;
        assert_eq!((bank.sent().len(), calls(&core).await.0), (4, 0));
    });
}

/// Правила сменились, пока биржа думала над ордером или пока его искали: отказ «не подходит под правила» — уже по прежним, новый ордер — сразу.
#[test]
fn rules_changed_during_the_search_are_not_missed() {
    big(async {
        let (core, bank) = hundred("770-fail-rules-early", &[Act::ToldLate(ErrorCode::OrderRejected)]).await;
        until("ордер", &core, || bank.sent().len() == 1).await;
        bank.st().verdict = Some(ErrorCode::OrderRejected);
        core.inner.swaps.pairs();
        a_while().await;
        bank.open();
        over(&core).await;
        assert_eq!(bank.sent().len(), 2);
        let (core, bank) = hundred("770-fail-rules-between", &[Act::Told(ErrorCode::OrderRejected)]).await;
        until("поиск", &core, || bank.st().asked[1] > 1).await;
        core.inner.swaps.pairs();
        let seen = bank.st().asked[1];
        until("ещё вопросы", &core, || bank.st().asked[1] > seen + 1).await;
        bank.st().verdict = Some(ErrorCode::OrderRejected);
        over(&core).await;
        assert_eq!(bank.sent().len(), 2);
    });
}

/// Кадр в памяти снят до ответа биржи — ордера нет; пришёл новый — ордер. Стакан запросом биржа не отдаёт, а опрос редкий: спросили один раз, дальше будит только кадр.
#[test]
fn old_frame_does_not_place_an_order() {
    big(async {
        let (core, bank) = stand("770-fail-frame").await;
        set(&core, "venue.order_poll_ms", Scope::Venue("mexc".into()), json!(60_000)).await;
        bank.put("USDC", "100");
        bank.act(&[Act::Part("40")]);
        bank.st().stream = Stream::Since(chrono::Utc::now());
        bank.st().rest_fails = true;
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("первый", &core, || back(&core, "a1").swap().is_some_and(|c| c.given == d("40"))).await;
        for _ in 0..3 {
            core.inner.swaps.frame(&v("mexc"));
            a_while().await;
        }
        assert_eq!((bank.sent().len(), bank.st().rests), (1, 1), "кадр прежний");
        bank.st().stream = Stream::Live;
        core.inner.swaps.frame(&v("mexc"));
        over(&core).await;
        assert_eq!((bank.sent(), bank.st().rests), (vec![d("100"), d("60")], 1));
    });
}

/// Нового кадра нет: стакан спрашивают запросом сразу, паузу опроса не ждут. Поток устарел — запросом каждый раз, и снимок до ответа биржи второй раз не берут.
#[test]
fn quiet_pair_is_asked_by_request() {
    big(async {
        for stale in [false, true] {
            let (core, bank) = stand(&format!("770-fail-rest-{stale}")).await;
            set(&core, "venue.order_poll_ms", Scope::Venue("mexc".into()), json!(60_000)).await;
            bank.put("USDC", "100");
            bank.act(&[Act::Part("40")]);
            bank.st().stream = if stale { Stream::Stale } else { Stream::Since(chrono::Utc::now()) };
            keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
            cash_swap::start(&core, "a1", &mexc());
            over(&core).await;
            let (at, rests) = { let s = bank.st(); (s.orders.iter().map(|x| x.0).collect::<Vec<_>>(), s.rests) };
            assert_eq!((at.len(), rests), (2, if stale { 2 } else { 1 }), "{stale}");
            assert!(at[1] - at[0] < chrono::TimeDelta::seconds(3), "{stale}: {}", at[1] - at[0]);
        }
    });
}

/// Ордер принят, номер назван, а потом отклонён: ответу «отказ» не верим, спрашиваем биржу. Она подтвердила — ждём того же события, что после прямого отказа.
#[test]
fn refusal_found_by_search_waits_for_its_event() {
    big(async {
        for (code, wait) in [(ErrorCode::OrderRejected, WaitFor::Rules), (ErrorCode::PriceOutOfRange, WaitFor::Frame)] {
            let (core, bank) = stand(&format!("770-fail-found-{code:?}")).await;
            set(&core, "venue.rate_limit_pause_ms", Scope::Venue("mexc".into()), json!(60_000)).await;
            bank.put("USDC", "100");
            bank.act(&[Act::Told(code)]);
            keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
            cash_swap::start(&core, "a1", &mexc());
            until("поиск", &core, || bank.st().asked[1] > 2).await;
            assert!(matches!(step(&core, "a1"), Swap::Sent { .. }), "{code:?}: номер назван — ордер на бирже есть");
            bank.st().verdict = Some(code);
            until("отказ", &core, || waits(&core, wait)).await;
            a_while().await;
            assert_eq!(bank.sent().len(), 1, "{code:?}: без события ордера нет");
            bank.st().verdict = None;
            if code == ErrorCode::OrderRejected {
                core.inner.swaps.pairs();
            } else {
                bank.st().bids = vec![("0.9998", "1000")];
                core.inner.swaps.frame(&v("mexc"));
            }
            over(&core).await;
            assert_eq!(bank.sent().len(), 2, "{code:?}");
        }
    });
}

/// Программа упала на ответе биржи: обмен поднимается сам, ордер найден, второго нет.
#[test]
fn crashed_task_goes_on() {
    big(async {
        let (core, bank) = hundred("770-fail-panic", &[Act::Panic]).await;
        over(&core).await;
        assert_eq!((bank.sent().len(), back(&core, "a1").amount()), (1, d("99.99")));
    });
}

/// Пока ордер более поздней сделки шёл, ранняя видела чужие деньги. Биржа ему отказала — ранняя просыпается сама, без события баланса.
#[test]
fn refusal_wakes_the_neighbour() {
    big(async {
        let (core, bank) = stand("770-fail-neighbour").await;
        bank.put("USDC", "100");
        bank.act(&[Act::HangNo(ErrorCode::OrderRejected)]);
        keep(&core, &[sold("2b", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "2b", &mexc());
        until("ордер 2b", &core, || bank.sent().len() == 1).await;
        keep(&core, &[sold("1a", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "1a", &mexc());
        until("1a ждёт", &core, || matches!(step(&core, "1a"), Swap::Ready { why: Some(w) } if w.contains("свободно"))).await;
        a_while().await;
        bank.open();
        until("1a", &core, || back(&core, "1a").swap().is_none()).await;
        assert_eq!(bank.sent().len(), 2);
    });
}

/// Встречные обмены, обоим «мало денег»: отказ одного другого не будит — ордеров два, а не поток.
#[test]
fn poor_neighbours_do_not_wake_each_other() {
    big(async {
        let (core, bank) = stand("770-fail-counter").await;
        bank.put("USDC", "100");
        bank.put("USDT", "100");
        bank.act(&vec![Act::No { code: ErrorCode::InsufficientBalance, unsent: false }; 50]);
        keep(&core, &[sold("1a", change("USDC", "USDT", "100", "mexc", ready())), sold("2b", change("USDT", "USDC", "100", "mexc", ready()))]).await;
        for id in ["1a", "2b"] {
            cash_swap::start(&core, id, &mexc());
        }
        until("оба", &core, || bank.sent().len() >= 2).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(bank.sent().len(), 2);
    });
}

/// Биржа изменений баланса не присылает: остаток смотрим снова через паузу опроса.
#[test]
fn silent_exchange_is_asked_again() {
    big(async {
        let (core, bank) = stand("770-fail-silent").await;
        set(&core, "venue.balance_events", Scope::Venue("mexc".into()), json!(false)).await;
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("ждёт", &core, || matches!(step(&core, "a1"), Swap::Ready { why: Some(w) } if w.contains("свободно"))).await;
        bank.put("USDC", "100");
        over(&core).await;
    });
}

/// Настройка «события есть» включена, а поток аккаунта адаптер не ведёт: остаток смотрим сами.
#[test]
fn adapter_without_stream_is_asked_again() {
    big(async {
        let (core, bank) = stand("770-fail-no-stream").await;
        bank.st().silent = true;
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("ждёт", &core, || matches!(step(&core, "a1"), Swap::Ready { why: Some(w) } if w.contains("свободно"))).await;
        bank.put("USDC", "100");
        over(&core).await;
    });
}

/// Событие о деньгах потерялось: после круга сверки остатков обмен смотрит счёт снова — и когда список валют у биржи уже убрали.
#[test]
fn reconcile_round_wakes_the_swap() {
    big(async {
        let (core, bank) = stand("770-fail-round").await;
        set(&core, "ledger.reconcile_interval_s", Scope::Global, json!(1)).await;
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("ждёт", &core, || matches!(step(&core, "a1"), Swap::Ready { why: Some(w) } if w.contains("свободно"))).await;
        core.inner.deps.settings.set("venue.quote_list", Scope::Venue("mexc".into()), None, "тест").await.unwrap();
        a_while().await;
        bank.put("USDC", "100");
        a_while().await;
        assert!(bank.sent().is_empty(), "события не было");
        let task = tokio::spawn(arb::core::reconcile::run(core.clone()));
        over(&core).await;
        task.abort();
    });
}

/// Обмен одной сделки ждёт — обмен другой валюты и другой биржи идёт.
#[test]
fn other_deals_go_on() {
    big(async {
        let (core, bank) = hundred("770-fail-others", &[Act::Lost { placed: false }]).await;
        bank.put("USDT", "50");
        until("ордер ушёл", &core, || bank.sent().len() == 1).await;
        keep(&core, &[sold("b2", change("USDT", "USDC", "50", "mexc", ready()))]).await;
        cash_swap::start(&core, "b2", &mexc());
        until("другая", &core, || matches!(back(&core, "b2"), UsdtReturn::Done { .. })).await;
        assert!(matches!(step(&core, "a1"), Swap::Sent { .. }));
    });
}
