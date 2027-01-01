//! Файл: tests/multicur_refuse_770.rs
//! Что делает: решение 770, П0.4 (С7) — биржа ↔ биржа, когда валюту бирж сеть монеты не принимает: новая сделка не начинается, причина
//! названа словами (сеть и валюта), идущая и открытая прежней сборкой сделки доводятся как раньше; бот, у которого биржи и сеть в
//! одной валюте (Ethereum, USDT), торгует. Монета — USDC: она есть в записанных справочниках сетей и BingX, и MEXC 2026-11-21 в обеих
//! сетях. Правила пар, σ и настройки расчёта — параметры теста (в записях их нет).
//! Кто вызывает: cargo test. От чего зависит: arb::core (dirctx, profit, net_cash, cash_return*), multicur_net_common, t533_common.
//! Настройки: ставит тест.

mod multicur_net_common;
mod t533_common;

use std::sync::Arc;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::dirctx::DirCtx;
use arb::core::dry::Mode;
use arb::core::profit::{Verdict, decide};
use arb::core::registry::{CoinEntry, Presence};
use arb::core::types::*;
use arb::core::{cash_return_attempt, ledger};
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::settings::scope::Scope;
use arb::settings::venue_quotes::{FIXED, LIST};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use multicur_net_common::{BASE_USDT, ETHEREUM, SUM};
use t533_common::{USDC_BASE, USDT_BSC, dir, set, v};

/// Запись справочника сетей биржи `id` о монете USDC в сети `chain` (None — BSC).
fn listed(core: &Core, chain: &Option<ChainId>, id: &str) -> CoinNetworkInfo {
    let nets = core.inner.networks.read().unwrap();
    let own = |i: &&CoinNetworkInfo| i.asset.ticker == "USDC" && i.asset.chain == *chain && i.asset.contract.is_some();
    nets[&v(id)].iter().find(own).expect("монета есть в записи").clone()
}

/// Правит запись валюты USDT сети `chain` у биржи `id`; None от `f` — записи больше нет.
fn cash_row(core: &Core, chain: &Option<ChainId>, id: &str, f: impl Fn(CoinNetworkInfo) -> Option<CoinNetworkInfo>) {
    let mut nets = core.inner.networks.write().unwrap();
    let own = |i: &CoinNetworkInfo| i.asset.ticker == "USDT" && i.asset.chain == *chain && i.asset.contract.is_some();
    let rows: Vec<_> = nets[&v(id)].iter().cloned().filter_map(|i| if own(&i) { f(i) } else { Some(i) }).collect();
    assert_ne!(rows, *nets[&v(id)], "запись USDT нашлась");
    nets.insert(v(id), Arc::new(rows));
}

/// Настройки расчёта: возврат в каждой сделке — сборка доходит и до комиссии возврата.
async fn tuned(core: &Core) {
    let all = [
        ("usdt_return.mode", json!("per_trade")),
        ("profit.sigma_window_min", json!(60)),
        ("profit.price_move_k", json!("1")),
        ("cex_cex.untaxed_ok", json!(true)),
    ];
    for (name, x) in all {
        set(core, name, Scope::Global, x).await;
    }
    for id in ["bingx", "mexc"] {
        let own = [
            ("profit.transit_mode", json!("manual")),
            ("profit.transit_manual_s", json!(40)),
            ("venue.networks_stale_s", json!(3600)),
            ("profit.liquidity_share_h", json!("0.5")),
        ];
        for (name, x) in own {
            set(core, name, Scope::Venue(id.into()), x).await;
        }
    }
}

/// Направление mexc → bingx по USDC сети `chain`; монета, пары и σ — в ядре. Без await: пересборка справочника не вклинится.
fn ready(core: &Core, chain: Option<ChainId>) -> Direction {
    let mut presence = vec![];
    for id in ["mexc", "bingx"] {
        let info = listed(core, &chain, id);
        presence.push(Presence {
            venue: v(id),
            ticker: "USDC".into(),
            network: Some(info.network.clone()),
            can_receive: true,
            can_send: true,
            can_buy: true,
            can_sell: true,
            excluded: vec![],
            info: Some(info),
            via: None,
            more: vec![],
            base_off: vec![],
        });
        let pair = SpotPairState {
            ticker: "USDC".into(),
            status: 1,
            online: true,
            api_buy: true,
            api_sell: true,
            step_size: Decimal::new(1, 2),
            min_notional: None,
            max_notional: None,
            min_qty: None,
            max_qty: None,
            order_block: None,
            price_band: None,
            cash: Cash::Base,
        };
        let (tickers, loaded_at) = (vec!["USDC".into()], chrono::Utc::now());
        let event = MarketEvent::SpotPairs { venue: v(id), tickers, pairs: vec![pair], loaded_at, cut: vec![] };
        core.inner.market.write().unwrap().apply(event);
    }
    let asset = presence[0].info.as_ref().unwrap().asset.clone();
    let way = Direction { asset: asset.clone(), ..dir(None) };
    let coin = CoinEntry {
        asset,
        presence,
        block: None,
        problem: None,
        wait: None,
        cex_cex: None,
        cex_cex_off: vec![],
        cex_cex_deny: vec![],
    };
    core.inner.coins.write().unwrap().live = Arc::new(vec![coin]);
    let now = chrono::Utc::now();
    let mut vol = core.inner.vol.lock().unwrap();
    for (s, p) in [(20, 1000), (10, 1001)] {
        let (at, p) = (now - chrono::Duration::seconds(s), Decimal::new(p, 3));
        vol.sample(&way.sell_on, &way.asset, &way.sell_cash, Side::Sell, &way.buy_on, p, at, Some(60));
    }
    drop(vol);
    way
}

/// Сделка прежней сборки: сети денег в записи нет.
fn previous_build(core: &Core, way: &Direction) -> Deal {
    let mut d = ledger::open(core, way, Value::Null, Decimal::ZERO, None);
    assert!(d.cash_net.is_some(), "у новой сделки сеть записана");
    d.cash_net = None;
    d
}

/// Биржи только в USDT, а сеть Base принимает USDC: отказ — до бюджета и ордера, в строке «Кандидатов» — сеть и валюта.
#[tokio::test]
async fn refused_before_deal_with_reason() {
    let (core, asked) = BASE_USDT.core("770-refuse-new", false).await;
    tuned(&core).await;
    let way = ready(&core, Some(BASE_USDT.chain()));
    let Verdict::Reject { reason, best } = Box::pin(decide(&core, &way, &Mode::Live)).await else { panic!("сделки быть не должно") };
    assert!(reason.starts_with("биржа ↔ биржа, сеть base: USDT не принимается"), "{reason}");
    assert!(reason.contains("валюта этой сети USDC"), "{reason}");
    assert!(best.is_none(), "до расчёта");
    assert!(asked.lock().unwrap().is_empty() && core.inner.deals.lock().unwrap().is_empty());
}

/// Та же монета и те же биржи: идущая и проданная сделки прежней сборки отказа не видят — их деньги едут по BSC, как раньше.
#[tokio::test]
async fn running_and_old_deals_are_not_refused() {
    let (core, asked) = BASE_USDT.core("770-refuse-old", false).await;
    tuned(&core).await;
    let way = ready(&core, Some(BASE_USDT.chain()));
    assert!(DirCtx::build(&core, &way).is_err(), "новой сделки нет");
    let mut d = previous_build(&core, &way);
    let cx = DirCtx::build_held(&core, &d).expect("идущая сделка собирается");
    assert_eq!((cx.usdt.chain, cx.usdt.contract), (None, Some(USDT_BSC)));
    assert_eq!(cx.usdt_b.unwrap().network, "BEP20", "комиссия возврата — той же сети");
    (d.at, d.step) = (v("bingx"), Step::Closed);
    core.inner.deals.lock().unwrap().insert(d.id.clone(), d.clone());
    let (from, to) = (v("bingx"), v("mexc"));
    Box::pin(cash_return_attempt::attempt(&core, &d.id, Decimal::from(SUM), (&from, &to), "u", arb::core::cash_return::Who::Bot)).await.unwrap_err();
    let rows = asked.lock().unwrap().clone();
    assert_eq!(rows, [("вывод", "bingx".to_string(), "BEP20".to_string(), None)]);
}

/// Бот Ethereum: монета Ethereum, биржи в USDT — направления на месте, деньги по Ethereum; сборка проходит целиком.
#[tokio::test]
async fn ethereum_usdt_directions_stay() {
    let (core, _) = ETHEREUM.core("770-refuse-eth", false).await;
    tuned(&core).await;
    let one = ready(&core, Some(ETHEREUM.chain()));
    let cx = DirCtx::build(&core, &one).unwrap();
    assert_eq!((cx.usdt.chain, cx.usdt.ticker.as_str()), (Some(ETHEREUM.chain()), "USDT"));
    assert_ne!(cx.usdt.contract, Some(USDT_BSC));
    assert_eq!(cx.usdt_b.unwrap().network, "ERC20");
    // Идущая сделка этой же сборки — по той же сети.
    let held = ledger::open(&core, &one, Value::Null, Decimal::ZERO, None);
    assert_eq!(DirCtx::build_held(&core, &held).unwrap().usdt.chain, Some(ETHEREUM.chain()));
}

/// Биржи в валюте сети Base (USDC): отказа из-за валюты нет. Направление через R = USDC при списке [USDT, USDC] — П4.2.
#[tokio::test]
async fn base_usdc_passes_currency_gate() {
    let (core, _) = multicur_net_common::BASE.core("770-refuse-usdc", false).await;
    let way = dir(Some(BASE_USDT.chain()));
    let net = arb::core::cash_chain::of_dir(&core, &way).unwrap();
    assert_eq!(arb::core::net_cash::gate(&core, &way, net.as_ref(), "USDC").unwrap(), "USDC");
    assert_eq!(arb::core::registry_chains::usdt_of(&core, net.as_ref()).unwrap(), USDC_BASE);
}

/// С5: выручка поедет bingx → mexc по сети монеты. Биржа продажи её не выводит, биржа покупки не принимает или справочник о ней
/// молчит — отказ до сделки, причина называет биржу, валюту и сеть. Идущую сделку это не задевает.
#[tokio::test]
async fn closed_return_net_is_refused_before_deal() {
    type Edit = fn(CoinNetworkInfo) -> Option<CoinNetworkInfo>;
    let cases: [(&str, Edit, &str); 3] = [
        ("bingx", |i| Some(CoinNetworkInfo { withdraw_enabled: false, ..i }), "bingx: вывод USDT в сети ERC20 не подтверждён"),
        ("mexc", |i| Some(CoinNetworkInfo { deposit_enabled: false, ..i }), "mexc: депозит USDT в сети ETH не подтверждён"),
        ("mexc", |_| None, "Биржа не подтвердила сеть и контракт расчётного токена"),
    ];
    let net = Some(ETHEREUM.chain());
    for (n, (id, edit, why)) in cases.into_iter().enumerate() {
        let (core, _) = ETHEREUM.core(&format!("770-refuse-closed-{n}"), false).await;
        tuned(&core).await;
        let way = ready(&core, net.clone());
        DirCtx::build(&core, &way).expect("открыто — проходит");
        let held = ledger::open(&core, &way, Value::Null, Decimal::ZERO, None);
        cash_row(&core, &net, id, edit);
        let e = DirCtx::build(&core, &way).err().expect("новой сделки нет");
        assert!(e.starts_with("биржа ↔ биржа, возврат USDT bingx → mexc: ") && e.contains(why), "{e}");
        DirCtx::build_held(&core, &held).expect("идущая сделка собирается");
    }
}

/// Монета BSC (сеть не указана): проверки сети возврата нет, как раньше.
#[tokio::test]
async fn bsc_coin_is_not_asked() {
    let (core, _) = ETHEREUM.core("770-refuse-bsc", false).await;
    tuned(&core).await;
    let way = ready(&core, None);
    cash_row(&core, &None, "mexc", |i| Some(CoinNetworkInfo { deposit_enabled: false, ..i }));
    let cx = DirCtx::build(&core, &way).unwrap();
    assert_eq!((cx.usdt.chain, cx.usdt.contract), (None, Some(USDT_BSC)));
}

/// П1.1, О1: после отката основную валюту биржи сменили — новых сделок на ней нет, причина названа и в журнале; идущая доводится;
/// вернули — торгует.
#[tokio::test]
async fn changed_base_currency_stops_new_deals() {
    let (core, _) = ETHEREUM.core("770-refuse-drift", false).await;
    tuned(&core).await;
    set(&core, LIST, Scope::Venue("bingx".into()), json!(["USDT"])).await;
    let way = ready(&core, Some(ETHEREUM.chain()));
    DirCtx::build(&core, &way).expect("сходится — торгует");
    let held = ledger::open(&core, &way, Value::Null, Decimal::ZERO, None);
    // Как после отката: старые записи биржи — в USDC, а venue.quote_asset — USDT. Отметка ставится мимо правил записи человека.
    let mark = |t: &'static str| core.inner.deps.settings.mark_now(FIXED, Scope::Venue("bingx".into()), move |_| Some(json!(t)), "тест").unwrap();
    mark("USDC");
    let e = DirCtx::build(&core, &way).err().expect("новой сделки нет");
    assert!(e.contains("bingx: основная валюта (venue.quote_asset) — USDT, а старые записи биржи — в USDC"), "{e}");
    DirCtx::build_held(&core, &held).expect("идущая сделка собирается");
    mark("USDT");
    DirCtx::build(&core, &way).expect("сошлось — торгует");
    mark("USDC");
    arb::core::quotes::report_drift(&core).await;
    core.inner.deps.journal.flushed().await;
    let log = core.inner.deps.journal.list(200, None).await.unwrap();
    assert!(log.iter().any(|x| x.kind == "core.quote_base" && x.message == e), "{e}");
}
