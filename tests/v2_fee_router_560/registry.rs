//! Файл: tests/v2_fee_router_560/registry.rs
//! Что делает: решение 560 — книга найденных комиссий и реестр (pools/v2_router_fee_reg.rs); записи пулов — из записи
//! узла (tests/data/v2_fee_router_2026-12-16), комиссии — её же (0, 500 и 3000 долей 1e-6):
//! исходы set_router_fee (записано, уже такая, в книге не старше — то же и другое значение, пула нет, запись не
//! подходит); наложение в put — копия записи без комиссии найденную не стирает, запись другого протокола по той же
//! ссылке (Uniswap V3, запись 2026-10-25) — книга забывает пул; drop_router_fee для пула не из книги ничего не пишет;
//! set_source_fee — пустая комиссия проверки найденную не стирает, своя комиссия пары её снимает; решение прохода
//! refresh_fees по пулу (pass) — источник fixed или не читается и пул в книге: ни одной записи; источник сменён на
//! pool: найденная снята, пара идёт на чтение своей; retain — книга пуста. Сторож по исходнику: в
//! pools/index_watch.rs нет прямого присваивания fee_pips и нет Registry::update — в update наложения нет, прямая
//! запись стёрла бы найденную комиссию.
//! Кто вызывает: tests/v2_fee_router_560/mod.rs (mod registry).
//! От чего зависит: arb::venues::bsc_dex::pools::{registry, v2_router_fee, v2_router_fee_reg}, tests/depth_common
//! (запись пула Uniswap V3), tests/v2_fee_router_560 (запись).
//! Настройки теста: dex.v2_fee_source, dex.v2_fee_method [babydogeswap].

use serde_json::{Value, json};

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::registry::Registry;
use arb::venues::bsc_dex::pools::v2_router_fee::Found;
use arb::venues::bsc_dex::pools::v2_router_fee_reg::{Pass, Set, pass};

use super::{DEX, ctx, entry, fee, fixture};

/// Комиссия записи реестра. Ошибок нет (паника — пула нет).
fn fee_of(reg: &Registry, r: &PoolRef) -> Option<u32> {
    reg.get(r).unwrap().pool.fee_pips
}

#[test]
fn set_router_fee_outcomes_follow_the_block_order() {
    let f = fixture();
    let (zero, half) = (fee(&f.pairs[0]), fee(&f.pairs[1]));
    let at = |pips, block| Found { pips, block };
    let reg = Registry::default();
    let e = entry(&f.pairs[0], "v2_fork", f.block);
    let r = e.pool.reference.clone();
    reg.put(e);
    // Записано: в книге не было пула; запись достоверна — копия пула для ядра уже с комиссией.
    let (set, pool) = reg.set_router_fee(&r, at(zero, f.block));
    assert_eq!(set, Set::Written { was: None });
    assert_eq!(pool.unwrap().fee_pips, Some(zero));
    assert_eq!(fee_of(&reg, &r), Some(zero));
    assert_eq!(reg.router_fee(&r), Some(at(zero, f.block)));
    // Уже такая: та же комиссия, блок не меньше — в книге обновлён блок, поколение состояния записи прежнее.
    let generation = reg.get(&r).unwrap().state_gen;
    assert_eq!(reg.set_router_fee(&r, at(zero, f.block + 2)).0, Set::Same);
    assert_eq!(reg.router_fee(&r), Some(at(zero, f.block + 2)));
    assert_eq!(reg.get(&r).unwrap().state_gen, generation);
    // В книге не старше: блок больше (то же значение и другое) или тот же блок с другой комиссией — не записано.
    let kept = Set::Newer(at(zero, f.block + 2));
    for late in [
        at(zero, f.block + 1),
        at(half, f.block + 1),
        at(half, f.block + 2),
    ] {
        let (set, pool) = reg.set_router_fee(&r, late);
        assert!(set == kept && pool.is_none(), "{late:?}");
    }
    assert_eq!(fee_of(&reg, &r), Some(zero));
    // Другая комиссия с большим блоком — записано, прежняя найденная отдана.
    let (set, _) = reg.set_router_fee(&r, at(half, f.block + 3));
    assert_eq!(set, Set::Written { was: Some(zero) });
    // Пула нет в реестре; запись — не простая пара V2 (вид без своего роутера).
    let gone = PoolRef::Contract(f.pairs[1].addr);
    assert_eq!(reg.set_router_fee(&gone, at(half, f.block)).0, Set::Gone);
    let other = entry(&f.pairs[2], "v2_fork_executor", f.block);
    let unfit = other.pool.reference.clone();
    reg.put(other);
    assert_eq!(reg.set_router_fee(&unfit, at(zero, f.block)).0, Set::Unfit);
    assert_eq!((reg.router_fee(&unfit), fee_of(&reg, &unfit)), (None, None));
}

#[test]
fn put_keeps_found_fee_and_book_forgets_what_is_not_a_plain_pair() {
    let f = fixture();
    let found = Found {
        pips: fee(&f.pairs[1]),
        block: f.block,
    };
    let reg = Registry::default();
    let e = entry(&f.pairs[1], "v2_fork", f.block);
    let r = e.pool.reference.clone();
    reg.put(e.clone());
    reg.set_router_fee(&r, found);
    // Перечитывание кладёт копию, снятую до записи комиссии (fee_pips = None), — комиссия на месте.
    reg.put(e.clone());
    assert_eq!(fee_of(&reg, &r), Some(found.pips));
    // По той же ссылке пришла запись другого протокола — книга забывает пул, комиссия записи — её собственная.
    let (mut v3, _, _) = crate::depth_common::aave_v3(&crate::depth_common::rec());
    v3.pool.reference = r.clone();
    let own = v3.pool.fee_pips;
    reg.put(v3);
    assert_eq!((reg.router_fee(&r), fee_of(&reg, &r)), (None, own));
    // Прежний вид вернулся — без нового доказательства комиссия не накладывается.
    reg.put(e.clone());
    assert_eq!(fee_of(&reg, &r), None);
    // Пул снят из реестра (retain) — книга его забывает; та же ссылка снова в реестре — без комиссии.
    reg.set_router_fee(&r, found);
    reg.retain(|_| false);
    assert_eq!(reg.router_fee(&r), None);
    reg.put(e);
    assert_eq!(fee_of(&reg, &r), None);
}

#[test]
fn drop_and_source_fee_touch_only_what_they_must() {
    let f = fixture();
    let own = fee(&f.pairs[2]);
    let reg = Registry::default();
    let mut e = entry(&f.pairs[2], "v2_fork", f.block);
    let r = e.pool.reference.clone();
    // Пул не из книги со своей комиссией пары: drop_router_fee ничего не пишет — версия реестра та же.
    e.pool.fee_pips = Some(own);
    reg.put(e);
    let version = reg.version();
    assert_eq!(reg.drop_router_fee(&r), None);
    assert_eq!((reg.version(), fee_of(&reg, &r)), (version, Some(own)));
    // Пустая комиссия проверки, пула в книге нет — как раньше: комиссия записи None.
    assert_eq!(reg.set_source_fee(&r, None), None);
    assert_eq!(fee_of(&reg, &r), None);
    // Пул в книге: пустая комиссия проверки найденную не стирает и реестр не пишет.
    let found = Found {
        pips: fee(&f.pairs[1]),
        block: f.block,
    };
    reg.set_router_fee(&r, found);
    let version = reg.version();
    assert_eq!(reg.set_source_fee(&r, None), None);
    assert_eq!((reg.version(), fee_of(&reg, &r)), (version, Some(found.pips)));
    // Своя комиссия пары из проверки — книга забывает пул, записана своя; снятая найденная отдана для журнала.
    assert_eq!(reg.set_source_fee(&r, Some(own)), Some(found.pips));
    assert_eq!((reg.router_fee(&r), fee_of(&reg, &r)), (None, Some(own)));
    // Снятие найденной: книга пуста, комиссия записи None.
    reg.set_router_fee(&r, found);
    assert_eq!(reg.drop_router_fee(&r), Some(found.pips));
    assert_eq!((reg.router_fee(&r), fee_of(&reg, &r)), (None, None));
}

/// Настройка DEX записи. Ошибок нет.
async fn set(c: &Ctx, name: &str, v: Option<Value>) {
    let scope = Scope::Dex(DEX.into());
    c.settings.set(name, scope, v, "тест").await.unwrap();
}

#[tokio::test]
async fn refresh_pass_keeps_found_fee_until_source_is_read_and_not_fixed() {
    let f = fixture();
    let c = ctx("v2fee560-pass", &f).await;
    let reg = Registry::default();
    let e = entry(&f.pairs[0], "v2_fork", f.block);
    let r = e.pool.reference.clone();
    reg.put(e);
    let found = Found {
        pips: fee(&f.pairs[0]),
        block: f.block,
    };
    reg.set_router_fee(&r, found);
    let (version, quiet) = (
        reg.version(),
        Pass {
            read: false,
            dropped: None,
        },
    );
    // Источник не читается (настройка не задана), потом fixed: пул в книге — ни одной записи, комиссия на месте.
    assert_eq!(pass(&c, &reg, &reg.get(&r).unwrap()), quiet);
    set(&c, "dex.v2_fee_source", Some(json!("fixed"))).await;
    assert_eq!(pass(&c, &reg, &reg.get(&r).unwrap()), quiet);
    assert_eq!((reg.version(), reg.router_fee(&r)), (version, Some(found)));
    // Источник сменён на pool с методом: найденная снята, книга пуста, пара идёт на чтение своей комиссии.
    set(&c, "dex.v2_fee_source", Some(json!("pool"))).await;
    set(&c, "dex.v2_fee_method", Some(json!("swapFee()"))).await;
    let got = pass(&c, &reg, &reg.get(&r).unwrap());
    let dropped = Some(found.pips);
    assert_eq!(got, Pass { read: true, dropped });
    assert_eq!((reg.router_fee(&r), fee_of(&reg, &r)), (None, None));
}

#[test]
fn index_watch_writes_pair_fee_only_through_registry_functions() {
    let path = format!(
        "{}/src/venues/bsc_dex/pools/index_watch.rs",
        env!("CARGO_MANIFEST_DIR")
    );
    let src = std::fs::read_to_string(path).unwrap();
    let code: Vec<&str> = src.lines().map(|l| l.split("//").next().unwrap_or(l)).collect();
    for l in &code {
        let assigned = l.split("fee_pips").skip(1).any(|rest| {
            let t = rest.trim_start();
            t.starts_with('=') && !t.starts_with("==")
        });
        assert!(!assigned && !l.contains(".update("), "прямая запись: {l}");
    }
    let calls = |what: &str| code.iter().any(|l| l.contains(what));
    assert!(calls(".set_source_fee(") && calls("v2_router_fee_reg::pass("));
}
