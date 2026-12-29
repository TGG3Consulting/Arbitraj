//! Файл: tests/relay_depth_528.rs
//! Что проверяет: решение 528 на числах журнала живого бота 15.12.2026 (сборка 5965bbb3) и примерах официальной
//! документации (живых ответов квот/max-withdrawal/withdrawable-amount не записано — docs/TASKS.md 528-2а, 528-2д):
//! • PWT 20261215043458007PWT (Bitget → KuCoin, вложено 286.93): на KuCoin глубины на 3188.28 из 4233.93 PWT, крайняя
//!   цена доступной части 0.0608; цель bsc_dex «+42.07» — перегон НЕ выбирается: (И1) убыток 85.34 % выше порога 20 %
//!   (stuck.relay_max_loss_pct из той же строки журнала); выручка части здесь не меньше 3188.28 × 0.0608 = 193.847424 до
//!   комиссии продажи — больше 42.07 (relay_reserve::better); продажа — доступной части (relay_part::qty = 3188.28),
//!   после исполнения части предел не действует (остаток — прежним путём);
//! • BANK 20261215035441874BANK (вложено 800): gate +777.54 против здесь +768.85 — gate выбирается, как раньше (убыток
//!   2.81 % ниже порога; без порога — то же); KuCoin держал 69426.00633504 BANK при 65506.80 сделки — relay_locked
//!   исключает перегон с KuCoin (только при venue.withdraw_ready_wait_ms; проверка — чистая функция held);
//! • кнопка «Продать и перегнать» (И1 не применяется): BANK 033842199 03:42:54 «здесь 460.85, gate 457.45» — здесь,
//!   как раньше; BANK 035441874 03:56:52 «здесь 749.16», целей нет — здесь;
//! • разбор withdraw_ready KuCoin (решение 574, бывш. 529 release-1216: main + trade) / Bybit / OKX — примеры ответов
//!   официальной документации, не запись: проверено только тестами, теоретически (docs/TASKS.md 574-а — запись с сервера);
//! • route_funds: пауза до пополнения, счётчик против гонки, снятие.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (relay_pick, relay_part, relay_reserve, relay_locked, manual_relay, route_funds, deal),
//! arb::venues (kucoin, bybit, okx withdraw_ready). Моков нет.

use std::str::FromStr;

use arb::core::deal::Deal;
use arb::core::manual_relay::{Pick, pick};
use arb::core::relay_reserve::{Est, Params, better};
use arb::core::types::{Asset, Direction, HoldItem, VenueId, WithdrawHold};
use rust_decimal::Decimal;
use serde_json::json;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

fn deal(id: &str, coin: &str, buy: &str, at: &str, qty: &str, invested: &str) -> Deal {
    let dir = Direction {
        asset: Asset { ticker: coin.into(), chain: None, contract: None },
        buy_on: v(buy),
        sell_on: v(at),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    let mut x = Deal::new(id.into(), dir, json!(null), Decimal::ZERO);
    x.at = v(at);
    x.qty = d(qty);
    x.invested = d(invested);
    x
}

/// Оценка цели без запаса (запас в журнале этих строк не выписан — сравнение по самой оценке журнала).
fn est(raw: &str) -> Est {
    let p = Params {
        k: Decimal::ZERO,
        sigma: Decimal::ZERO,
        transit_s: Decimal::ZERO,
        share: None,
        c: Decimal::ZERO,
        keep: Decimal::ONE,
    };
    Est { raw: d(raw), reserve: Decimal::ZERO, base: Decimal::ZERO, closure: None, p }
}

#[test]
fn pwt_relay_to_dex_not_chosen() {
    let pwt = deal("20261215043458007PWT", "PWT", "bitget", "kucoin", "4233.93", "286.93");
    let max = Some(d("20"));
    let loss = arb::core::relay_pick::over_max(&pwt, d("42.07"), max).expect("выше порога");
    assert_eq!(loss.round_dp(2), d("85.34"));
    // Без порога — фильтра нет (как раньше).
    assert_eq!(arb::core::relay_pick::over_max(&pwt, d("42.07"), None), None);
    // Выручка части здесь до комиссии не меньше F_h × крайняя цена — больше оценки bsc_dex.
    let part = d("3188.28") * d("0.0608");
    assert_eq!(part, d("193.847424"));
    assert!(!better(Some(part), &est("42.07")));
    // Раньше: здесь «нет котировки» — любая цель с плюсом лучше (так был выбран bsc_dex).
    assert!(better(None, &est("42.07")));
}

#[tokio::test]
async fn pwt_sells_available_part_here() {
    let mut pwt = deal("20261215043458007PWT", "PWT", "bitget", "kucoin", "4233.93", "286.93");
    let cap = arb::core::relay_part::Cap::of(&pwt, d("3188.28"));
    assert_eq!(arb::core::relay_part::qty(&pwt), d("4233.93"));
    let inside = arb::core::relay_part::scoped(Some(cap.clone()), async {
        let at_decision = arb::core::relay_part::qty(&pwt);
        // Исполнено 3188.28 (fills::trade уменьшает deal.qty) — предел не действует, остаток прежним путём.
        pwt.qty = d("1045.65");
        (at_decision, arb::core::relay_part::qty(&pwt))
    })
    .await;
    assert_eq!(inside, (d("3188.28"), d("1045.65")));
    // Предел — только своей сделки.
    let other = deal("20261215043520405PWT", "PWT", "bitget", "kucoin", "4233.93", "177.08");
    let o = arb::core::relay_part::scoped(Some(cap), async { arb::core::relay_part::qty(&other) }).await;
    assert_eq!(o, d("4233.93"));
}

#[test]
fn bank_gate_chosen_as_before() {
    let bank = deal("20261215035441874BANK", "BANK", "binance", "kucoin", "65506.80", "800.00");
    for max in [Some(d("20")), None] {
        assert_eq!(arb::core::relay_pick::over_max(&bank, d("777.54"), max), None);
    }
    assert!(better(Some(d("768.85")), &est("777.54")));
}

#[test]
fn bank_kucoin_locked_excludes_sender() {
    let item = |amount: &str| HoldItem {
        asset: "BANK".into(),
        amount: d(amount),
        reason: "lockedAmount".into(),
    };
    let h = WithdrawHold::of(vec![item("69426.00633504")]);
    let why = arb::core::relay_locked::held(&h, "BANK", d("65506.80")).expect("держит не меньше");
    assert!(why.contains("69426.00633504 BANK"), "{why}");
    let less = WithdrawHold::of(vec![item("1000")]);
    assert_eq!(arb::core::relay_locked::held(&less, "BANK", d("65506.80")), None);
    assert_eq!(arb::core::relay_locked::held(&WithdrawHold::of(vec![]), "BANK", d("65506.80")), None);
}

#[test]
fn button_keeps_choice_without_threshold() {
    let g = (v("gate"), d("457.45"));
    assert_eq!(pick(Some(d("460.85")), &[g]), Pick::Here);
    assert_eq!(pick(Some(d("749.16")), &[]), Pick::Here);
    // Кнопка порога не применяет: здесь нет котировки — цель с плюсом, как раньше.
    assert_eq!(pick(None, &[(v("bsc_dex"), d("42.07"))]), Pick::There(v("bsc_dex"), d("42.07")));
}

#[test]
fn withdraw_ready_doc_examples() {
    // KuCoin: x-response-example «Get Withdrawal Quotas» (как tests/withdraw_locked.rs) — availableAmount "0".
    let ex = json!({"currency":"BTC","limitBTCAmount":"15.79590095","usedBTCAmount":"0.00000000","quotaCurrency":"USDT",
        "limitQuotaCurrencyAmount":"999999.00000000","usedQuotaCurrencyAmount":"0","remainAmount":"15.79590095",
        "availableAmount":"0","withdrawMinFee":"0.0005","innerWithdrawMinFee":"0","withdrawMinSize":"0.001",
        "isWithdrawEnabled":true,"precision":8,"chain":"BTC","reason":null,"lockedAmount":"0"});
    // Решение 574: свободно = main + trade (trade — при venue.withdraw_from_trade). ПРИМЕР ДОКУМЕНТАЦИИ, НЕ ЗАПИСЬ:
    // x-response-example «Get Account List - Spot» (spec/rest/api/openapi-account-account.json, api-3470125) —
    // USDT trade available 26.66759503, main available 0.01, holds 0. Склейка двух примеров (квота — из одного,
    // счета — из другого), а не ответ одной минуты (docs/TASKS.md 574-а).
    let acc = json!([{"id":"548674591753","currency":"USDT","type":"trade","balance":"26.66759503",
        "available":"26.66759503","holds":"0"},{"id":"63355cd156298d0001b66e61","currency":"USDT","type":"main",
        "balance":"0.01","available":"0.01","holds":"0"}]);
    let avail = |t: &str| -> Decimal {
        acc.as_array().unwrap().iter().filter(|b| b["type"] == t)
            .map(|b| d(b["available"].as_str().unwrap())).sum()
    };
    let (trade, main) = (avail("trade"), avail("main"));
    let kd = arb::venues::kucoin::withdraw_ready::decide;
    let r = kd(&ex, trade, main, true, d("26.67759503")).unwrap();
    assert_eq!((r.ready, r.free), (Some(true), Some(d("26.67759503"))));
    let r = kd(&ex, trade, main, true, d("26.67759504")).unwrap();
    assert_eq!(r.ready, Some(false));
    let r = kd(&ex, trade, main, false, d("0.01")).unwrap();
    assert_eq!((r.ready, r.free), (Some(true), Some(d("0.01"))));
    // Bybit: пример «Get Withdrawable Amount».
    let by = json!({"limitAmountUsd":"595051.7","withdrawableAmount":{
        "FUND":{"coin":"USDT","withdrawableAmount":"155805.847","availableBalance":"155805.847"},
        "UTA":{"coin":"USDT","withdrawableAmount":"498751.0882","availableBalance":"498751.0882"}}});
    let r = arb::venues::bybit::withdraw_ready::parse(&by, "FUND", d("155805.847")).unwrap();
    assert_eq!(r.ready, Some(true));
    let r = arb::venues::bybit::withdraw_ready::parse(&by, "FUND", d("155805.848")).unwrap();
    assert_eq!(r.ready, Some(false));
    let r = arb::venues::bybit::withdraw_ready::parse(&by, "FUND,UTA", d("600000")).unwrap();
    assert_eq!(r.free, Some(d("654556.9352")));
    // OKX: пример «Get maximum withdrawals» (data).
    let okx = json!([
        {"ccy":"BTC","maxWd":"124","maxWdEx":"125","spotOffsetMaxWd":"","spotOffsetMaxWdEx":""},
        {"ccy":"ETH","maxWd":"10","maxWdEx":"12","spotOffsetMaxWd":"","spotOffsetMaxWdEx":""}
    ]);
    assert_eq!(arb::venues::okx::withdraw_ready::parse(&okx, "ETH").unwrap(), d("10"));
    assert_eq!(arb::venues::okx::withdraw_ready::parse(&okx, "USDT").unwrap(), Decimal::ZERO);
}

#[test]
fn route_funds_wait_until_topup() {
    use arb::core::route_funds as rf;
    let dir = Direction {
        asset: Asset { ticker: "T528".into(), chain: None, contract: None },
        buy_on: v("kucoin_528"),
        sell_on: v("bsc_dex"),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    let now = chrono::Utc::now();
    let e = rf::epoch(&dir.buy_on, &dir.buy_cash);
    assert!(rf::hold(&dir, e, now));
    assert_eq!(rf::waiting(&dir).map(|w| w.0), Some(v("kucoin_528")));
    // Поступление не котируемой монеты — пауза остаётся; котируемой — снята.
    let main = ["USDT".to_string()];
    rf::on_balance(&dir.buy_on, "PWT", d("1"), &main, "USDT");
    assert!(rf::waiting(&dir).is_some());
    rf::on_balance(&dir.buy_on, "USDT", d("10"), &main, "USDT");
    assert!(rf::waiting(&dir).is_none());
    // Гонка: пополнение после чтения счётчика — пауза не ставится.
    let seen = rf::epoch(&dir.buy_on, &dir.buy_cash);
    rf::release(&dir.buy_on);
    assert!(!rf::hold(&dir, seen, now));
    assert!(rf::waiting(&dir).is_none());
}

#[test]
fn kucoin_115004_withdraw_frequency_is_retried() {
    // Живой ответ KuCoin 14.12.2026 18:24:47: «KuCoin, код 115004: withdrawal frequency is too fast».
    use arb::core::transfer_locked::is_locked;
    use arb::gateway::errors::ErrorCode;
    use arb::venues::kucoin::errors::{Op, from_code};
    let msg = "withdrawal frequency is too fast";
    let raw = json!({"code": "115004", "msg": msg}).to_string();
    let e = from_code("115004", msg, Op::Withdraw, &raw);
    assert_eq!(e.code, ErrorCode::WithdrawLocked);
    assert_eq!(e.message, "KuCoin, код 115004: withdrawal frequency is too fast");
    assert!(is_locked(&e));
    // Не у вывода — прежний класс (отказ по операции).
    assert_ne!(from_code("115004", msg, Op::Other, &raw).code, ErrorCode::WithdrawLocked);
}

#[test]
fn pwt_compare_on_one_s() {
    use arb::core::relay_part_target::{pick_s, s_of};
    let q = d("4233.93");
    // KuCoin (здесь): глубина 3195.37 из 4233.93, крайняя цена 0.0608.
    let f_h = Some(d("3195.37"));
    // Bitget: глубина 3114.93 из прихода 4228.93. Решение 661 (Ф5): комиссия 5 PWT уже вычтена из прихода всего Q —
    // продать там можно ровно 3114.93 (единицы 1:1), а не 3114.93 × Q / приход = 3118.61.
    let f_bitget = d("3114.93");
    assert_eq!(s_of(q, f_h, Some(f_bitget)), Some(f_bitget));
    assert!(f_bitget < d("3195.37"));
    // bsc_dex — глубина на всё: S = F_h.
    assert_eq!(s_of(q, f_h, None), f_h);
    // Полная глубина везде (BANK) — S = Q: оценки на части нет, прежний путь.
    assert_eq!(s_of(d("65506.80"), None, None), None);
    // «Здесь» на S bsc_dex не меньше 3195.37 × 0.0608 до комиссии; оценка bsc_dex на S не больше, чем на всё Q (+42.07:
    // затраты перевода те же, продаётся меньше) — DEX не выбран.
    let here_s = d("3195.37") * d("0.0608");
    assert_eq!(here_s, d("194.278496"));
    let t = [(v("bsc_dex"), d("42.07"), Some(here_s))];
    assert_eq!(pick_s(None, &t), Pick::Here);
    // BANK: S нет у целей — pick_s = pick, gate как раньше.
    let bank = [(v("gate"), d("777.54"), None), (v("bitget"), d("773.79"), None)];
    assert_eq!(pick_s(Some(d("768.85")), &bank), Pick::There(v("gate"), d("777.54")));
    assert_eq!(
        pick(Some(d("768.85")), &[(v("gate"), d("777.54")), (v("bitget"), d("773.79"))]),
        Pick::There(v("gate"), d("777.54"))
    );
}
