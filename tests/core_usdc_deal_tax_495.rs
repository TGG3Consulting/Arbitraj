//! Файл: tests/core_usdc_deal_tax_495.rs
//! Что делает: решение 495 — живой бот 29.11.2026 (сборка cb03daa5e, 21:01): кандидаты «USDC: bitget → binance» /
//! «→ xt» отказаны «USDC: налог перевода не измерен (ни одна DEX не проверила монету) …», хотя base_dex измерил налоги
//! USDC Base (журнал 29.11 10:49 и 10:54: «dex.check USDC: налоги перевода измерены (eth_simulateV1): из пула 0%, в пул
//! 0%, на адрес 0%»). Причина: transfer_tax::pct не брал замер расчётной монеты DEX для получателя-биржи (решение 277 —
//! правило перегона денег) и для монеты сделки. Проверяется:
//! (1) монета сделки (Carry::Deal) — налог по замеру, как у любой монеты; без замера — UNMEASURED, как раньше;
//! (2) перегон денег (Carry::Cash) той же монеты получателю-бирже — как требует решение 277 (замер не берётся);
//! (3) ожидание зачисления USDC как монеты сделки на бирже-получателе регистрируется: приход = вывод − комиссия вывода
//!     BingX в сети BASE из записи (0.01) − налог по замеру; у перегона денег — только опрос, как раньше;
//! (4) проверка налогов USDC Base, когда USDC есть в справочнике монет, — не «служебная» (is_quote = нет: экрану и
//!     пересборке), USDT BSC вне справочника — по-прежнему служебная.
//! Данные: справочник сетей BingX 2026-11-21 (tests/data/bingx_2026-11-21/config_getall.json: USDC в сети BASE, адрес
//! 0x8335…2913, комиссия вывода 0.01), налоги — разбор записанного ответа узла на пробу переводов
//! (tests/data/service_tax_2026-10-25, налоги 0 — как живой замер USDC Base); ненулевой налог подставлен, чтобы отличить
//! «замер» от «0».
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{transfer_tax, credit_expect, ticker_index}, t489_common, usdt277_common. Моков нет.

mod t489_common;
#[path = "usdt277_common/mod.rs"]
mod usdt277_common;

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::Core;
use arb::core::transfer_tax::{self, Carry};
use arb::core::types::{Asset, ChainId, CheckState, CoinCheck, TokenTaxes};
use arb::core::{credit_expect, ticker_index};
use arb::gateway::contract::VenueKind;
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use t489_common::{NEW, book, feed, raw, set, start, v};

/// Сеть Base ядра (dex.chain площадки base_dex).
fn base() -> ChainId {
    ChainId("base".into())
}

/// Ядро: bingx и mexc (биржи, USDT), bsc_dex (сеть по умолчанию) и base_dex (Base, расчётная монета USDC —
/// dex.settlement_contract из записи BingX); справочник сетей BingX записи 2026-11-21. Возвращает: ядро и USDC Base
/// (монета ядра из справочника сетей) с записью сети BASE. Паника — записи нет.
async fn core(name: &str) -> (Core, Asset, arb::core::types::CoinNetworkInfo) {
    let core = start(name, false, false).await;
    core.inner
        .kinds
        .write()
        .unwrap()
        .extend([(v("base_dex"), VenueKind::Dex), (v("mexc"), VenueKind::Cex)]);
    let (bsc, bd, mx) = (
        Scope::Venue("bsc_dex".into()),
        Scope::Venue("base_dex".into()),
        Scope::Venue("mexc".into()),
    );
    set(&core, "dex.chain", bsc, json!("bsc")).await;
    set(&core, "dex.default_chain", Scope::Global, json!("bsc")).await;
    for (n, val) in [
        ("dex.chain", json!("base")),
        ("venue.enabled", json!(true)),
        ("venue.quote_asset", json!("USDC")),
    ] {
        set(&core, n, bd.clone(), val).await;
    }
    for (n, val) in [
        ("venue.enabled", json!(true)),
        ("venue.quote_asset", json!("USDT")),
        ("venue.balance_events", json!(true)),
    ] {
        set(&core, n, mx.clone(), val).await;
    }
    set(
        &core,
        "venue.base_network",
        Scope::Venue("bingx".into()),
        json!("BASE"),
    )
    .await;
    let list = feed(&core, NEW, raw(&core, NEW));
    let net = list
        .iter()
        .find(|i| i.network == "BASE" && i.asset.ticker == "USDC")
        .expect("USDC BASE в записи BingX")
        .clone();
    assert_eq!(
        net.asset.chain,
        Some(base()),
        "USDC BASE — монета сети Base"
    );
    let usdc = net.asset.contract.unwrap();
    set(
        &core,
        "dex.settlement_contract",
        bd,
        json!(usdc.to_string()),
    )
    .await;
    let bsc_usdt = list
        .iter()
        .find(|i| i.network == "BEP20" && i.asset.ticker == "USDT")
        .and_then(|i| i.asset.contract)
        .unwrap();
    *core.inner.usdt.write().unwrap() = Ok(bsc_usdt);
    (core, net.asset.clone(), net)
}

/// Проверка налогов USDC Base площадки base_dex с данными налогами (как шлёт service_tax.rs, сеть — dex.chain).
fn usdc_check(asset: &Asset, t: TokenTaxes) -> CoinCheck {
    CoinCheck {
        venue: v("base_dex"),
        asset: asset.clone(),
        taxes: CheckState::Known(t),
        source: arb::venues::bsc_dex::check::taxes::SOURCE.into(),
        checked_at: Some(Utc::now()),
        wait: None,
    }
}

/// Проверку — в рынок ядра (как tick.rs по событию CoinCheck).
fn apply(core: &Core, c: CoinCheck) {
    core.inner
        .market
        .write()
        .unwrap()
        .apply(MarketEvent::CoinCheck(c));
}

/// Ожидание зачисления перевода USDC bingx → mexc суммы 100 в сети BASE. Возвращает: зарегистрировано ли.
async fn ticket(core: &Core, usdc: &Asset, carry: Carry) -> bool {
    credit_expect::ticket(
        core,
        "d1",
        &v("bingx"),
        &v("mexc"),
        usdc,
        "BASE",
        Decimal::new(100, 0),
        carry,
    )
    .await
    .is_some()
}

#[tokio::test]
async fn deal_coin_uses_measured_tax_cash_keeps_277() {
    let (core, usdc, net) = core("usdc-deal").await;
    assert_eq!(net.fee_for(Decimal::new(100, 0)), Some(Decimal::new(1, 2)));
    // Без замера — как раньше: биржа ↔ биржа не торгуется (cex_cex.untaxed_ok не задана).
    let e = transfer_tax::pct(&core, &v("mexc"), &usdc, Carry::Deal).unwrap_err();
    assert!(e.contains(transfer_tax::UNMEASURED), "{e}");
    assert!(
        !ticket(&core, &usdc, Carry::Deal).await,
        "без замера — опрос"
    );
    // Замер base_dex (налоги 0, как в журнале 29.11 10:49).
    apply(&core, usdc_check(&usdc, usdt277_common::usdt_taxes()));
    assert_eq!(
        transfer_tax::pct(&core, &v("mexc"), &usdc, Carry::Deal),
        Ok(Decimal::ZERO)
    );
    let cash = transfer_tax::pct(&core, &v("mexc"), &usdc, Carry::Cash).unwrap_err();
    assert!(
        cash.contains(transfer_tax::UNMEASURED),
        "решение 277: {cash}"
    );
    let got = credit_expect::arrival(
        &core,
        &v("bingx"),
        &v("mexc"),
        &usdc,
        "BASE",
        Decimal::new(100, 0),
        Carry::Deal,
    )
    .await;
    assert_eq!(got, Ok(Decimal::new(9999, 2)), "100 − 0.01 комиссии BingX");
    assert!(
        ticket(&core, &usdc, Carry::Deal).await,
        "как у любой монеты"
    );
    assert!(
        !ticket(&core, &usdc, Carry::Cash).await,
        "перегон денег — опрос"
    );
    // Ненулевой замер берётся как есть (не «0 по настройке»).
    let mut t = usdt277_common::usdt_taxes();
    t.transfer_pct = Decimal::new(5, 1);
    apply(&core, usdc_check(&usdc, t));
    assert_eq!(
        transfer_tax::pct(&core, &v("mexc"), &usdc, Carry::Deal),
        Ok(Decimal::new(5, 1))
    );
    let got = credit_expect::arrival(
        &core,
        &v("bingx"),
        &v("mexc"),
        &usdc,
        "BASE",
        Decimal::new(100, 0),
        Carry::Deal,
    )
    .await
    .unwrap();
    assert_eq!(got, Decimal::new(9999, 2) * Decimal::new(995, 3));
}

#[tokio::test]
async fn registered_settlement_coin_check_is_not_service_only() {
    let (core, usdc, _) = core("usdc-quote").await;
    let check = usdc_check(&usdc, usdt277_common::usdt_taxes());
    // Справочник монет пуст — служебная проверка (как USDT). Фоновая пересборка ядра могла уже заполнить карту —
    // ставим пустую явно, без await до проверки.
    *core.inner.tickers.write().unwrap() = ticker_index::index_of(&[]);
    assert!(transfer_tax::is_quote(&core, &check));
    let coins = book::built(&core);
    assert!(
        coins.iter().any(|c| c.asset == usdc),
        "USDC Base — монета справочника (биржа ↔ биржа)"
    );
    *core.inner.tickers.write().unwrap() = ticker_index::index_of(&coins);
    assert!(!transfer_tax::is_quote(&core, &check), "монета справочника");
    // USDT BSC в справочник не входит — служебная, как по решению 277.
    let mut usdt = check.clone();
    usdt.venue = v("bsc_dex");
    usdt.asset = Asset {
        chain: None,
        ticker: "USDT".into(),
        contract: Some(core.inner.usdt.read().unwrap().clone().unwrap()),
    };
    assert!(transfer_tax::is_quote(&core, &usdt));
}
