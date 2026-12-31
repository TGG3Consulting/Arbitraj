//! Файл: tests/multicur_events_770.rs
//! Что проверяет: решение 770, П5.1 (К26) — свой перевод и своя сделка во второй валюте биржи не выглядят чужими деньгами: приход возврата USDC
//! ожидается и прикрепляется к сделке, налог перевода у него — как у возврата основной валюты, ожидание вывода называет валюту. Списка валют нет —
//! USDC остаётся монетой, как раньше.
//! Проверка механизма, не запись: события и налог СОСТАВЛЕНЫ, сети, комиссии и адреса — из записанных ответов BingX и MEXC
//! (tests/multicur_money_common two). Обмен валют (own_swap_is_silent) появится в П6.2.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod t533_common;

use arb::core::transfer_tax::{self, Carry};
use arb::core::types::*;
use arb::core::{Core, credit_event, credit_expect, withdraw_wait};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use multicur_money_common::{d, deal, keep, pending, two, usdc, way};
use multicur_net_common::{ETHEREUM, big};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};

/// Ожидание прихода возврата USDC bingx → mexc, 300.
async fn expected(core: &Core) -> Option<arb::core::credit_watch::Ticket> {
    credit_expect::ticket(core, "a1u", &v("bingx"), &v("mexc"), &usdc(core), "ERC20", d("300"), Carry::Cash).await
}

fn change(ticker: &str, delta: Decimal, kind: BalanceKind, own: bool) -> BalanceChange {
    BalanceChange {
        venue: v("mexc"),
        asset: Asset { chain: None, ticker: ticker.into(), contract: None },
        delta,
        kind,
        own,
        tx_hash: None,
        at: chrono::Utc::now(),
        source: "составлено".into(),
        account: None,
        log_index: None,
    }
}

/// Записи журнала этого вида.
async fn told(core: &Core, kind: &str) -> usize {
    core.inner.deps.journal.list(1000, None).await.unwrap().iter().filter(|e| e.kind == kind).count()
}

/// Тексты записей журнала этого вида, старые — первыми.
async fn texts(core: &Core, kind: &str) -> Vec<String> {
    let mut all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.sort_by_key(|e| e.id);
    all.into_iter().filter(|e| e.kind == kind).map(|e| e.message).collect()
}

async fn stand(name: &str) -> Core {
    let (core, _) = two(name).await;
    for id in ["bingx", "mexc"] {
        set(&core, "venue.balance_events", Scope::Venue(id.into()), json!(true)).await;
    }
    set(&core, "transfer.credit_amount_tolerance_pct", Scope::Venue("mexc".into()), json!("1")).await;
    set(&core, "cex_cex.untaxed_ok", Scope::Global, json!(true)).await;
    keep(&core, &[deal("a1", way(Some(ETHEREUM.chain()), "mexc", "bingx"), vec![pending("bingx", "mexc", "300", Some("USDC"))])]).await;
    core
}

/// Приход возврата USDC — свой: ожидание есть, событие к нему прикреплено, тревоги «баланс изменился не ботом» нет. Своя продажа за USDC
/// тоже молчит. Чужой приход той же валюты по-прежнему виден.
#[test]
fn own_return_of_second_currency_is_silent() {
    big(async {
        let core = stand("770-events-own").await;
        let came = credit_expect::arrival(&core, &v("bingx"), &v("mexc"), &usdc(&core), "ERC20", d("300"), Carry::Cash).await.unwrap();
        assert!(came > d("290") && came < d("300"), "минус комиссия вывода: {came}");
        let ticket = expected(&core).await.expect("credit_of_r_is_expected");
        credit_event::on_change(&core, change("USDC", came, BalanceKind::Deposit, false)).await;
        credit_event::on_change(&core, change("USDC", d("70"), BalanceKind::Other, true)).await;
        // Обмен валют (П6.2, К26): обе его стороны биржа присылает как свой ордер — тревоги нет.
        credit_event::on_change(&core, change("USDC", d("-100"), BalanceKind::Other, true)).await;
        credit_event::on_change(&core, change("USDT", d("99.9"), BalanceKind::Other, true)).await;
        assert_eq!((told(&core, "core.balance_external").await, told(&core, "core.credit_event").await), (0, 1));
        drop(ticket);
        credit_event::on_change(&core, change("USDC", d("55"), BalanceKind::Deposit, false)).await;
        assert_eq!(told(&core, "core.balance_external").await, 1, "ожидания нет — деньги чужие");
    });
}

/// Нет списка валют: USDC — монета, её единицы на биржах не подтверждены, ожидания по событию нет — как до решения 770.
#[test]
fn without_list_usdc_is_a_coin() {
    big(async {
        let core = stand("770-events-one").await;
        let asset = usdc(&core);
        for id in ["bingx", "mexc"] {
            core.inner.deps.settings.set("venue.quote_list", Scope::Venue(id.into()), None, "тест").await.unwrap();
        }
        core.inner.cash_addr.write().unwrap().clear();
        assert!(arb::core::cash_rate::unit(&core, "USDT", false).is_none());
        let t = credit_expect::ticket(&core, "a1u", &v("bingx"), &v("mexc"), &asset, "ERC20", d("300"), Carry::Cash).await;
        assert!(t.is_none());
    });
}

/// Налог перевода возврата на биржу — правило денег (решение 277), а не замер монеты; та же монета как предмет сделки — по замеру.
#[test]
fn r_has_no_transfer_tax() {
    big(async {
        let core = stand("770-events-tax").await;
        let asset = usdc(&core);
        let check = CoinCheck {
            venue: v("ethereum_dex"),
            asset: asset.clone(),
            taxes: CheckState::Known(TokenTaxes { buy_pct: d("0"), sell_pct: d("0"), transfer_pct: d("3") }),
            source: "составлено".into(),
            checked_at: Some(chrono::Utc::now()),
            wait: None,
        };
        assert!(transfer_tax::is_quote(&core, &check), "служебная монета, в справочнике монет её нет");
        core.inner.market.write().unwrap().apply(MarketEvent::CoinCheck(check));
        let tax = |to: &str, carry| transfer_tax::pct(&core, &v(to), &asset, carry).unwrap();
        assert_eq!([tax("mexc", Carry::Cash), tax("mexc", Carry::Deal), tax("ethereum_dex", Carry::Cash)], ["0", "3", "3"].map(d));
    });
}

/// Возврат USDC на кошелёк DEX: налог перевода промежуточной монеты меряет сама площадка, её проверка доходит до рынка ядра — приход ожидается событием. Замера нет —
/// ожидания нет, приход ведётся опросом.
#[test]
fn r_on_the_wallet_is_expected_by_the_event() {
    big(async {
        let core = stand("770-events-wallet").await;
        set(&core, "venue.balance_events", Scope::Venue("ethereum_dex".into()), json!(true)).await;
        set(&core, "transfer.credit_amount_tolerance_pct", Scope::Venue("ethereum_dex".into()), json!("1")).await;
        keep(&core, &[deal("a2", way(Some(ETHEREUM.chain()), "ethereum_dex", "bingx"), vec![pending("bingx", "ethereum_dex", "300", Some("USDC"))])]).await;
        let asset = usdc(&core);
        let wait = async || credit_expect::ticket(&core, "a2u", &v("bingx"), &v("ethereum_dex"), &asset, "ERC20", d("300"), Carry::Cash).await;
        assert!(wait().await.is_none(), "налог не измерен");
        let check = CoinCheck {
            venue: v("ethereum_dex"),
            asset: asset.clone(),
            taxes: CheckState::Known(TokenTaxes { buy_pct: d("0"), sell_pct: d("0"), transfer_pct: d("0") }),
            source: "составлено".into(),
            checked_at: Some(chrono::Utc::now()),
            wait: None,
        };
        core.inner.market.write().unwrap().apply(MarketEvent::CoinCheck(check));
        let ticket = wait().await.expect("приход ожидается событием");
        let came = credit_expect::arrival(&core, &v("bingx"), &v("ethereum_dex"), &asset, "ERC20", d("300"), Carry::Cash).await.unwrap();
        let mut c = change("USDC", came, BalanceKind::Deposit, false);
        (c.venue, c.asset, c.account) = (v("ethereum_dex"), asset.clone(), Some(DexAccountId("w".into())));
        credit_event::on_change(&core, c).await;
        assert_eq!(told(&core, "core.balance_external").await, 0);
        let all = texts(&core, "core.credit_event").await;
        let [asked, came] = &all[..] else { panic!("{all:#?}") };
        assert!(asked.starts_with("a2u: зачисление USDC только по опросу статуса"), "{asked}");
        assert!(came.contains("a2u: ожидалось "), "{came}");
        drop(ticket);
    });
}

/// Строка ожидания вывода называет валюту возврата, а не «монету»; у монеты сделки текст прежний.
#[test]
fn r_is_cash_in_withdraw_wait() {
    big(async {
        let core = stand("770-events-wait").await;
        set(&core, "venue.withdraw_ready_wait_ms", Scope::Venue("bingx".into()), json!(100)).await;
        let gw = core.inner.deps.gw.get(&v("bingx")).await.unwrap();
        for ticker in ["USDC", "USDT", "XCOIN"] {
            let asset = Asset { chain: None, ticker: ticker.into(), contract: None };
            withdraw_wait::before(&core, "a1u", &v("bingx"), &gw, &asset, d("300")).await;
        }
        let deals = core.inner.deals.lock().unwrap();
        let lines = serde_json::to_string(&deals["a1"].timeline).unwrap();
        let has = |t: &str| lines.contains(&format!("доступности {t}"));
        assert_eq!([has("USDC"), has("USDT"), has("монеты"), has("XCOIN")], [true, true, true, false], "{lines}");
    });
}
