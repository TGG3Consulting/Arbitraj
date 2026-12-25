//! Файл: tests/v2_fee_router_560/sums.rs
//! Что делает: решение 560 — суммы доказательства на настоящем хранилище настроек (SQLite) и правило «подходит ли пул»:
//! суммы из настроек (check/quoter_fee_sums.rs sums) и снятие повторов по входам (inputs, few) — задан только
//! money.max_per_trade_usd: сумма одна, «мало сумм» (причина называет check.probe_usdt и signal.probe_usd);
//! check.probe_usdt равна максимуму — после снятия повторов вход один; check.probe_usdt не задана — пропущена без
//! ошибки, задан меньший signal.probe_usd — входов два. Значения — живого бота (16.12.2026): money.max_per_trade_usd
//! до 2000, check.probe_usdt 20, signal.probe_usd 10. Перевод суммы во вход в тесте — в единицы расчётной монеты с 18
//! знаками (USDT в BSC); перевод по курсу промежуточной монеты и цене пула (склейка both) тестом не покрыт.
//! allowed (pools/v2_router_fee.rs): источник fixed и вид v2_fork — да; источник pool, источник не задан, вид без
//! своего роутера (v2_fork_executor) — нет. Настройка dex.quoter_virtual = да у вида V2 ничего не меняет: виртуальный
//! квотер вид V2 не поддерживает (quote/virtual_quoter.rs supports), квотером остаётся роутер — да.
//! Кто вызывает: tests/v2_fee_router_560/mod.rs (mod sums).
//! От чего зависит: arb::venues::bsc_dex::{check::quoter_fee_sums, parts, pools::v2_router_fee, quote::virtual_quoter,
//! num}, arb::settings, tests/v2_fee_router_560 (запись).

use std::str::FromStr;

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::gateway::contract::VenueKind;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::quoter_amount::MAX;
use arb::venues::bsc_dex::check::quoter_fee_sums::{few, inputs, sums};
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::num;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::v2_router_fee::{Source, allowed, source};
use arb::venues::bsc_dex::quote::virtual_quoter;

use super::{DEX, ctx, entry, fixture};

/// Число из строки. Ошибок нет.
fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Сумма в расчётной монете → вход в её единицах (18 знаков, USDT в BSC). Ошибок нет.
fn units(v: Decimal) -> Option<U256> {
    num::to_units(v, 18)
}

/// Задаёт или очищает настройку в области. Ошибок нет.
async fn set(c: &Ctx, name: &str, scope: Scope, v: Option<Value>) {
    c.settings.set(name, scope, v, "тест").await.unwrap();
}

#[tokio::test]
async fn sums_come_from_settings_and_repeats_are_dropped_by_token_units() {
    let f = fixture();
    let c = ctx("v2fee560-sums", &f).await;
    // Направления с DEX: биржа, привязанная к кошельку DEX (решение 132), — как у сверки (check/quoter_amount.rs).
    c.settings.venue_kinds().set([
        ("bingx".to_string(), VenueKind::Cex),
        ("bsc_dex".to_string(), VenueKind::Dex),
    ]);
    let acc = c.settings.accounts();
    acc.add("w1", "Кошелёк BingX", "wallet.w1.key", "w1", "тест")
        .await
        .unwrap();
    acc.map_set("bingx", Some("w1"), "тест").await.unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let parts = Parts::new(c.clone());
    let p = parts.pools(tx);
    let venue = Scope::Venue("bsc_dex".into());
    // Ничего не задано — сумм нет, ошибки нет.
    assert!(sums(&p).is_empty());
    // Задан только наш максимум: сумма одна. Сторона глубокая — её сумма сверки равна максимуму, второго входа нет.
    set(&c, MAX, Scope::Global, Some(json!(2000))).await;
    let max = d("2000");
    assert_eq!(sums(&p), [max]);
    let own = (Some(max), units(max));
    let one = inputs(own, &sums(&p), units);
    assert_eq!(one, [units(max).unwrap()]);
    let why = few(one.len(), one.len()).unwrap();
    assert!(why.starts_with("мало сумм") && why.contains("(покупка 1, продажа 1)"));
    assert!(why.contains("check.probe_usdt") && why.contains("signal.probe_usd"));
    // check.probe_usdt равна максимуму: у стороны с суммой сверки = максимуму она не пересчитывается — вход один;
    // у стороны без своей суммы сверки обе суммы дают один и тот же вход — повтор по единицам токена снят.
    set(&c, "check.probe_usdt", venue.clone(), Some(json!(2000))).await;
    assert_eq!(sums(&p), [max, max]);
    assert_eq!(inputs(own, &sums(&p), units).len(), 1);
    assert_eq!(inputs((None, None), &sums(&p), units).len(), 1);
    // check.probe_usdt не задана — пропущена без ошибки; задан меньший signal.probe_usd — входов два.
    set(&c, "check.probe_usdt", venue.clone(), None).await;
    set(&c, "signal.probe_usd", Scope::Global, Some(json!(10))).await;
    assert_eq!(sums(&p), [max, d("10")]);
    let two = inputs(own, &sums(&p), units);
    assert_eq!(two, [units(max).unwrap(), units(d("10")).unwrap()]);
    assert_eq!(few(two.len(), two.len()), None);
    // Значения живого бота: три разные суммы; сумма, не переводящаяся во вход, пропускается.
    set(&c, "check.probe_usdt", venue, Some(json!(20))).await;
    assert_eq!(sums(&p), [max, d("20"), d("10")]);
    assert_eq!(inputs(own, &sums(&p), units).len(), 3);
    let only_small = |v: Decimal| units(v).filter(|_| v < d("20"));
    assert_eq!(inputs((None, None), &sums(&p), only_small).len(), 1);
}

/// Решение 667: бирж нет, строка «DEX ↔ DEX» привязана — максимум и есть check.probe_usdt, вторая сумма — его половина.
/// Привязали биржу с суммой — половины нет, как раньше.
#[tokio::test]
async fn bot_without_exchanges_has_two_sums() {
    let f = fixture();
    let c = ctx("v2fee667-alone", &f).await;
    c.settings.venue_kinds().set([
        ("bingx".to_string(), VenueKind::Cex),
        ("bsc_dex".to_string(), VenueKind::Dex),
    ]);
    let acc = c.settings.accounts();
    for w in ["w1", "w2"] {
        acc.add(w, w, &format!("wallet.{w}.key"), w, "тест").await.unwrap();
    }
    acc.map_set(arb::settings::accounts::ROW_DEX_DEX, Some("w1"), "тест").await.unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let parts = Parts::new(c.clone());
    let p = parts.pools(tx);
    set(&c, MAX, Scope::Global, Some(json!(1_000_000))).await;
    set(&c, "check.probe_usdt", Scope::Venue("bsc_dex".into()), Some(json!(20))).await;
    assert_eq!(sums(&p), [d("20"), d("20"), d("10")]);
    let own = (Some(d("20")), units(d("20")));
    let n = inputs(own, &sums(&p), units).len();
    assert_eq!((n, few(n, n)), (2, None));
    // Займ ни суммы, ни максимума не меняет.
    set(&c, "dex_dex.loan_max_usd", Scope::Venue("bsc_dex".into()), Some(json!(7))).await;
    assert_eq!(sums(&p), [d("20"), d("20"), d("10")]);
    acc.map_set("bingx", Some("w2"), "тест").await.unwrap();
    assert_eq!(sums(&p), [d("1000000"), d("20")]);
}

#[tokio::test]
async fn allowed_only_plain_pair_with_router_and_fixed_source() {
    let f = fixture();
    let c = ctx("v2fee560-allowed", &f).await;
    let dex = Scope::Dex(DEX.into());
    let pair = entry(&f.pairs[0], "v2_fork", f.block);
    // Источник не задан — нет (и «не читается» — не fixed).
    assert_eq!(source(&c, pair.family), Source::Unknown);
    assert!(!allowed(&c, &pair));
    // Источник fixed и вид v2_fork — да.
    set(&c, "dex.v2_fee_source", dex.clone(), Some(json!("fixed"))).await;
    assert_eq!(source(&c, pair.family), Source::Fixed);
    assert!(allowed(&c, &pair));
    // Вид без своего роутера (сверяется обменом через исполнитель, решение 280) — нет.
    assert!(!allowed(&c, &entry(&f.pairs[0], "v2_fork_executor", f.block)));
    // Запись с иным состоянием (не два резерва пары V2; здесь — состояние пула Uniswap V3 записи 2026-10-25) — нет.
    let mut odd = pair.clone();
    odd.pool.state = crate::depth_common::aave_v3(&crate::depth_common::rec())
        .0
        .pool
        .state;
    assert!(!allowed(&c, &odd));
    // dex.quoter_virtual = да: вид V2 виртуальный квотер не поддерживает — квотером остаётся роутер, пул подходит.
    set(&c, "dex.quoter_virtual", dex.clone(), Some(json!(true))).await;
    assert!(!virtual_quoter::on(&c, DEX, pair.family.proto));
    assert!(allowed(&c, &pair));
    // Источник pool — нет.
    set(&c, "dex.v2_fee_source", dex, Some(json!("pool"))).await;
    assert_eq!(source(&c, pair.family), Source::Own);
    assert!(!allowed(&c, &pair));
}
