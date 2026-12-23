//! Файл: tests/core_sold_manually_587.rs
//! Что делает: решение 587 — «Продано вручную»: сумма, которую бот сам везёт на площадку покупки, = своя выручка минус
//! комиссия + ввод человека. Числа живых сделок PIT и JCT (tests/sold_587_common). Проверяется: сумма части; части на двух
//! площадках; ввод 0, площадка покупки, режим separate и «Продать и перегнать», запрет биржа → биржа, группа докупки;
//! потолок повтора после записи и чтения; старые записи; вопрос, хронология и часть показывают одни числа.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, arb::settings, tests/sold_587_common. Моков нет.

mod sold_587_common;

use arb::core::cash_return_deal::own_cap;
use arb::core::cash_return_parts as parts;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::coin_group::hold_parts;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::ledger::save;
use arb::gateway::contract::VenueKind;
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, entries, start, start_with};
use sold_587_common::{d, deal, jct, pit, sold, sold_manually, v, wait_deal};

/// Все части «не вернулись»: (площадка, сумма). Площадок в реестре нет — перегон начинается и не состоится.
async fn lost(core: &arb::core::Core, id: &str, n: usize) -> Vec<(String, Decimal)> {
    let done = |x: &Deal| {
        let all = parts::all(x);
        all.len() == n && all.iter().all(|p| matches!(p, UsdtReturn::NotReturned { .. }))
    };
    let x = wait_deal(core, id, done).await;
    let rows = parts::all(&x).into_iter().map(|p| match p {
        UsdtReturn::NotReturned { amount, at, .. } => (at.0.clone(), *amount),
        other => panic!("ждали «не вернулись», а {other:?}"),
    });
    rows.collect()
}

#[tokio::test]
async fn part_is_bot_minus_fee_plus_input() {
    let (core, j) = start(&dir("s587pit"), None).await;
    let x = pit("a1PIT");
    let bot = sold(&x);
    assert_eq!(bot.round_dp(4), d("44.8595"));
    save(&core, &x).await;
    // Вложено в остаток 729 PIT — 0.0000001128…: ввод 0.0000001 в его пределах, едет сам.
    sold_manually(&core, "a1PIT", "0.0000001").await.unwrap();
    let want = bot + d("0.0000001");
    let e = entries(&j, "core.usdt_return", "a1PIT: возврат USDT").await;
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].message.contains(&want.to_string()), "{}", e[0].message);
    assert_eq!(lost(&core, "a1PIT", 1).await, vec![("bsc_dex".into(), want)]);
    let y = deal(&core, "a1PIT");
    assert_eq!((y.step, y.proceeds), (Step::Closed, want));
    assert_eq!(y.usdt_return_skip, None);
}

#[tokio::test]
async fn two_venues_two_parts() {
    let (core, j) = start(&dir("s587jct"), None).await;
    save(&core, &jct("a2JCT")).await;
    // Вложено в остаток 335.58 — ввод 335 едет сам; бот продавал только на бирже, часть человека на DEX не потеряна.
    sold_manually(&core, "a2JCT", "335").await.unwrap();
    let cex = d("21943.3") * d("0.006248") - d("0.1371");
    let want = vec![("bsc_dex".to_string(), d("335")), ("mexc".to_string(), cex)];
    assert_eq!(lost(&core, "a2JCT", 2).await, want);
    assert_eq!(entries(&j, "core.usdt_return", "a2JCT: возврат USDT").await.len(), 2);
}

#[tokio::test]
async fn unproven_part_waits_and_the_other_goes() {
    let (core, j) = start(&dir("s587mix"), None).await;
    save(&core, &jct("a3JCT")).await;
    // 342.29 больше вложенного 335.58, проверить нечем (настройки нет) — часть DEX ждёт кнопки, биржевая едет.
    let text = sold_manually(&core, "a3JCT", "342.29").await.unwrap();
    assert!(text.contains("ждут кнопки «Перегнать»"), "{text}");
    let e = entries(&j, "core.usdt_return", "a3JCT: возврат USDT").await;
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].message.contains("mexc → bingx"), "{}", e[0].message);
    let x = deal(&core, "a3JCT");
    match parts::get(&x, Some(&v("bsc_dex"))) {
        Some(UsdtReturn::NotReturned { amount, why, .. }) => {
            assert_eq!(*amount, d("342.29"));
            assert!(why.contains("ввод 342.29") && why.contains("335.58 USDT"), "{why}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn zero_input_same_venue_and_modes() {
    // Ввод 0 — едет только доля бота; бот не продавал — ничего.
    let (core, _j) = start(&dir("s587zero"), None).await;
    save(&core, &pit("b1PIT")).await;
    sold_manually(&core, "b1PIT", "0").await.unwrap();
    assert_eq!(lost(&core, "b1PIT", 1).await, vec![("bsc_dex".into(), sold(&pit("x")))]);
    let mut x = pit("b2PIT");
    (x.sells, x.proceeds) = (vec![], Decimal::ZERO);
    save(&core, &x).await;
    let text = sold_manually(&core, "b2PIT", "0").await.unwrap();
    assert!(text.contains("возвращать нечего"), "{text}");
    assert!(parts::all(&deal(&core, "b2PIT")).is_empty());
    // Монеты на площадке покупки: ввод уже дома, часть бота с другой биржи едет.
    let mut x = jct("b3JCT");
    x.at = v("bingx");
    save(&core, &x).await;
    sold_manually(&core, "b3JCT", "342.29").await.unwrap();
    assert_eq!(lost(&core, "b3JCT", 1).await[0].0, "mexc");
    // separate: возврата нет, вопрос и ответ говорят об этом; «Продать и перегнать» — возврат есть.
    let set = vec![("usdt_return.mode", Scope::Global, json!("separate"))];
    let (core, _j) = start_with(&dir("s587sep"), None, set).await;
    save(&core, &pit("b4PIT")).await;
    let ask = core.manual_records()[0].button("sold_man").unwrap().input.clone().unwrap();
    assert!(ask.contains("Возврат по сделке выключен"), "{ask}");
    let text = sold_manually(&core, "b4PIT", "0").await.unwrap();
    assert!(text.contains("деньги останутся на"), "{text}");
    assert!(parts::all(&deal(&core, "b4PIT")).is_empty());
    let mut x = pit("b5PIT");
    x.return_usdt = true;
    save(&core, &x).await;
    sold_manually(&core, "b5PIT", "0").await.unwrap();
    assert_eq!(lost(&core, "b5PIT", 1).await.len(), 1);
}

#[tokio::test]
async fn cex_ban_and_group() {
    // Запрет биржа → биржа (решение 249): перегона нет, причина — запрет, и в вопросе тоже.
    let set = vec![("venue.cex_cex", Scope::Venue("mexc".into()), json!(false))];
    let (core, j) = start_with(&dir("s587ban"), None, set).await;
    *core.inner.kinds.write().unwrap() = vec![(v("mexc"), VenueKind::Cex), (v("bingx"), VenueKind::Cex)];
    let mut x = jct("c1JCT");
    x.at = v("mexc");
    save(&core, &x).await;
    let ask = core.manual_records()[0].button("sold_man").unwrap().input.clone().unwrap();
    assert!(ask.contains("бот не начнёт") && ask.contains("запрещён"), "{ask}");
    sold_manually(&core, "c1JCT", "335").await.unwrap();
    let bot = d("21943.3") * d("0.006248") - d("0.1371");
    assert_eq!(lost(&core, "c1JCT", 1).await, vec![("mexc".into(), bot + d("335"))]);
    assert!(entries(&j, "core.usdt_return", "c1JCT: возврат USDT").await.is_empty());
    // Сделка группы докупки, закрытая человеком, в общий возврат не идёт — свой (решение 394, п. 13).
    let mut y = deal(&core, "c1JCT");
    (y.at, y.relays) = (y.direction.sell_on.clone(), 0);
    y.group = Some(Box::new(DealGroup::new("g1")));
    let one = vec![(v("mexc"), d("471.96"))];
    assert_eq!(hold_parts(&mut y, one.clone()), one);
    assert!(y.group.as_ref().unwrap().left);
    // Та же сделка без ввода человека ждёт общего возврата, как раньше.
    y.human_sales.clear();
    y.group = Some(Box::new(DealGroup::new("g1")));
    assert!(hold_parts(&mut y, one).is_empty());
}

#[tokio::test]
async fn cap_after_reload_and_old_records() {
    let (core, _j) = start(&dir("s587cap"), None).await;
    save(&core, &pit("d1PIT")).await;
    sold_manually(&core, "d1PIT", "44.88").await.unwrap();
    // Запись в JSON и обратно: потолок повтора и «Перегнать» = бот + ввод, лишнего не режет.
    let j = serde_json::to_string(&deal(&core, "d1PIT")).unwrap();
    let y: Deal = serde_json::from_str(&j).unwrap();
    let all = sold(&y) + d("44.88");
    assert_eq!(own_cap(&core, &y, &v("bsc_dex"), all + d("5")), all);
    assert_eq!(y.human_sales.len(), 1);
    assert!(!y.human_sales[0].hold);
    // Живая закрытая сделка до решения читается, лишнего поля не пишет.
    let raw = include_str!("data/restart_filled_2026-12-04/deal_DOS.json");
    let mut raw: serde_json::Value = serde_json::from_str(raw).unwrap();
    // Плановой прибыли в выписанной записи нет (как в tests/api_allowances_uses_586.rs).
    raw["plan_profit_usd"] = json!("0");
    let old: Deal = serde_json::from_value(raw).unwrap();
    assert!(old.human_sales.is_empty());
    assert!(!serde_json::to_string(&old).unwrap().contains("human_sales"));
    // Старая «Продано вручную» (usdt_return_skip): сумма — не больше продаж бота, как раньше.
    let mut o = pit("d2PIT");
    o.usdt_return_skip = Some("продано вручную человеком".into());
    o.proceeds += d("44.88");
    assert_eq!(own_cap(&core, &o, &v("bsc_dex"), o.proceeds), sold(&o));
}

#[tokio::test]
async fn question_note_and_part_show_same_numbers() {
    let (core, _j) = start(&dir("s587txt"), None).await;
    save(&core, &jct("e1JCT")).await;
    let b = core.manual_records()[0].button("sold_man").unwrap().clone();
    let ask = b.input.clone().unwrap();
    // Бот: 21943.3 × 0.006248 = 137.10; за вычетом комиссии 136.96; вложено в остаток 335.58.
    for part in ["Бот продал 21943 JCT на 137.10 USDT", "54783.8 JCT", "136.96 USDT своей", "335.58 USDT", "(0 — ничего)"] {
        assert!(ask.contains(part), "нет «{part}»: {ask}");
    }
    assert_eq!(b.confirm.matches("{usdt}").count(), 1, "{}", b.confirm);
    let yes = b.confirm_with(Some("335"));
    assert!(yes.contains("за 335 USDT") && yes.contains("136.96 USDT своей выручки"), "{yes}");
    let text = sold_manually(&core, "e1JCT", "335").await.unwrap();
    let x = deal(&core, "e1JCT");
    assert_eq!(x.result_usd, Some(x.proceeds - x.invested - x.spent));
    let total = (sold(&jct("x")) + d("335")).to_string();
    let note = x.timeline.iter().map(|(_, t)| t).find(|t| t.starts_with("Продано вручную (")).unwrap();
    assert!(note.contains("за 335 USDT (ввод)") && note.contains(&total), "{note}");
    assert!(note.contains("ввод подтверждён"), "{note}");
    assert!(text.contains("335.00 USDT") && text.contains("136.96 USDT"), "{text}");
}
