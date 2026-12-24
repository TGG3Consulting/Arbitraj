//! Файл: tests/universe_rate_common/mod.rs
//! Что делает: общая сцена тестов решения 640-б (курс вселенной с шагом): площадка eth_dex с настройками записи rec579 и 6291 пара Uniswap V2
//! Ethereum из записи r11 (tests/data/universe_rate_640/README.md) в реестре вселенной; встречный пары — хаб, как при подключении.
//! Условное: пороги глубины и отбора мелких заданы здесь; обмены сверх шага (swap) — формула пары по записанным резервам.
//! Кто вызывает: tests/universe_rate_*_640.rs. От чего зависит: tests/route_common, arb::venues::bsc_dex.
#![allow(dead_code)]

use std::collections::HashSet;

use alloy_primitives::{Address, U256, address};
use serde_json::{Value, json};

use arb::core::types::{Asset, PoolRef, PoolState, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::parts_universe::Universe;
use arb::venues::bsc_dex::pools::graph_cache::graph_settings;
use arb::venues::bsc_dex::pools::graph_round::{self, RoundOut};
use arb::venues::bsc_dex::pools::graph_snap::Basis;
use arb::venues::bsc_dex::pools::graph_work::Work;
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::pools::{graph_full, rate_held, rate_turn, universe_sides};
use arb::venues::bsc_dex::tokens::Tokens;
use arb::venues::bsc_dex::tokens_universe;

use super::route_common::{base, ctx};

pub const USDT: Address = address!("0xdac17f958d2ee523a2206206994597c13d831ec7");
pub const WETH: Address = address!("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2");
pub const WETH_USDT: PoolRef = PoolRef::Contract(address!("0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852"));
/// Пулов пары в графе — не больше стольких.
pub const PER_EDGE: usize = 4;

/// Сцена: площадка, вселенная, окружение её служб, токены с якорем.
pub struct Scene {
    pub p: Parts,
    pub u: Universe,
    pub c: Ctx,
    pub t: Tokens,
}

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("tests/data/universe_rate_640/{name}")).unwrap()
}

fn hex(s: &str) -> U256 {
    U256::from_str_radix(s, 16).unwrap()
}

pub async fn set(p: &Parts, name: &str, v: Value) {
    p.ctx.settings.set(name, Scope::Venue("eth_dex".into()), Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
}

pub async fn unset(p: &Parts, name: &str) {
    p.ctx.settings.set(name, Scope::Venue("eth_dex".into()), None, "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// Площадка без пулов: настройки записи rec579, пороги сцены; `on` — курс с шагом включён.
pub async fn place(on: bool) -> Scene {
    let p = Parts::new(ctx().await.for_place("eth_dex"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string("tests/data/rec579/scenario.json").unwrap()).unwrap();
    for k in all["settings"].as_array().unwrap() {
        let scope = match k["scope"].as_str().unwrap() {
            "global" => Scope::Global,
            "venue" => Scope::Venue("eth_dex".into()),
            dex => Scope::Dex(dex.trim_start_matches("dex:").into()),
        };
        let name = k["name"].as_str().unwrap();
        p.ctx.settings.set(name, scope, Some(k["value"].clone()), "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    set(&p, "dex.min_pool_liquidity_usd", json!(100)).await;
    set(&p, "dex.shallow_pools_per_pair", json!(2)).await;
    set(&p, "dex.graph_background", json!(true)).await;
    if on {
        set(&p, rate_held::STEP, json!(1)).await;
        set(&p, rate_held::LOST, json!(60)).await;
    }
    let u = p.universe();
    u.tokens.sync(None, &tokens_universe::anchor(&p.ctx));
    for l in read("tokens.txt").lines() {
        let (a, d) = l.split_once(' ').unwrap();
        if let Ok(d) = d.parse() {
            u.tokens.remember_decimals(a.parse().unwrap(), d);
            p.tokens.remember_decimals(a.parse().unwrap(), d);
        }
    }
    for t in [&u.tokens, &p.tokens] {
        t.remember_decimals(USDT, 6); // В записи decimals расчётной монеты не спрашивали: она закреплена настройкой.
    }
    let c = p.service_ctx();
    let t = u.tokens.anchored_now(&c);
    Scene { p, u, c, t }
}

/// Пары записи: встречный — как при подключении (universe_sides.rs of).
pub fn pairs(c: &Ctx) -> Vec<Entry> {
    let tokens: Vec<Address> = read("tokens.txt").lines().map(|l| l.split_once(' ').unwrap().0.parse().unwrap()).collect();
    let sample = base("uniswap_v2", None, USDT, WETH, USDT);
    let one = |l: &str| {
        let f: Vec<&str> = l.split(' ').collect();
        let (t0, t1) = (tokens[f[1].parse::<usize>().unwrap()], tokens[f[2].parse::<usize>().unwrap()]);
        let (coin, counter) = universe_sides::of(c, sample.family, (t0, t1));
        let mut e = sample.clone();
        e.pool.venue = VenueId("eth_dex".into());
        e.pool.reference = PoolRef::Contract(f[0].parse().unwrap());
        (e.pool.token0, e.pool.token1, e.coin, e.usdt) = (t0, t1, coin, counter);
        e.pool.state = PoolState::V2 { reserve0: hex(f[3]), reserve1: hex(f[4]) };
        e
    };
    read("pairs.txt").lines().map(one).collect()
}

/// Сцена записи: все пары — пулы вселенной.
pub async fn scene(on: bool) -> Scene {
    let s = place(on).await;
    for e in pairs(&s.c) {
        s.u.reg.put(e);
    }
    s
}

impl Scene {
    pub fn basis(&self) -> Basis {
        Basis { settings: graph_settings(&self.c), usdt: USDT, usdt_dec: 6 }
    }

    /// Первая сборка, как у владельца графа: наполнение курсов, карта с нуля, слежение за изменениями.
    pub fn start(&self) -> Work {
        rate_turn::seed(&self.c, &self.u.reg, &self.basis(), &|| true);
        self.u.reg.graph_cache().bg().changes.track(true);
        self.full()
    }

    /// Карта с нуля.
    pub fn full(&self) -> Work {
        let (mut w, _) = graph_full::build(&self.c, &self.u.reg, &self.t, self.basis(), &|| true).unwrap();
        w.publish(PER_EDGE);
        w
    }

    /// Изменённые с прошлого раза пулы.
    pub fn drain(&self) -> HashSet<PoolRef> {
        self.u.reg.graph_cache().bg().changes.drain().0
    }

    /// Накопительный круг по отмеченным реестром пулам.
    pub fn round(&self, w: &mut Work) -> RoundOut {
        graph_round::round(&self.c, &self.u.reg, &self.t, w, self.drain(), PER_EDGE, &|| true).map_err(|e| e.1).unwrap()
    }

    /// Свои пулы со встречным `x`.
    pub fn with_counter(&self, x: Address) -> usize {
        self.u.reg.snapshot().iter().filter(|e| e.usdt == x).count()
    }

    /// Поколение удержанного курса `x` (0 — записи нет).
    pub fn generation(&self, x: Address) -> u64 {
        self.u.reg.depth().held().table().generation(&x)
    }
}

/// Рынок знает USDT и WETH и считает глубину своих пулов сейчас, как после своего круга графа.
pub fn market_depth(s: &Scene) {
    let named = |ticker: &str, a: Address| Asset { chain: None, ticker: ticker.into(), contract: Some(a) };
    s.p.tokens.set(&[named("USDT", USDT), named("WETH", WETH)]);
    for e in s.p.registry.snapshot() {
        let _ = s.p.registry.depth().depth(&s.p.ctx, &s.p.registry, &s.p.tokens, &e, 6);
    }
}

/// Записанные Sync пары «WETH — USDT» по порядку: резервы после обмена.
pub fn syncs() -> Vec<(U256, U256)> {
    let rows = read("syncs.txt");
    let hit = rows.lines().map(|l| l.split(' ').collect::<Vec<_>>()).filter(|f| WETH_USDT == PoolRef::Contract(f[2].parse().unwrap()));
    hit.map(|f| (hex(f[3]), hex(f[4]))).collect()
}

/// Новые резервы пула — как после события Sync.
pub fn sync(reg: &Registry, r: &PoolRef, (reserve0, reserve1): (U256, U256)) {
    reg.update(r, |e| e.pool.state = PoolState::V2 { reserve0, reserve1 }).expect("пул в реестре");
}

/// Условный обмен: в пул пришло `bp` сотых процента резерва token0 (формула пары, комиссия 0,3 %).
pub fn swap(reg: &Registry, r: &PoolRef, bp: u64) {
    let PoolState::V2 { reserve0: a, reserve1: b } = reg.entry(r).unwrap().pool.state else { panic!("не V2") };
    let x = a * U256::from(bp) / U256::from(10_000);
    let paid = x * U256::from(997);
    sync(reg, r, (a + x, b - paid * b / (a * U256::from(1000) + paid)));
}

/// Копия пула с другим адресом, резервами ×`num`/`den` и ценой на `n` сотых процента выше — условная.
pub fn copy(e: &Entry, n: u64, (num, den): (u64, u64)) -> Entry {
    let mut c = e.clone();
    let PoolState::V2 { reserve0, reserve1 } = e.pool.state else { panic!("не V2") };
    let k = |x: U256| x * U256::from(num) / U256::from(den);
    c.pool.state = PoolState::V2 { reserve0: k(reserve0), reserve1: k(reserve1) * U256::from(10_000 + n) / U256::from(10_000) };
    c.pool.reference = PoolRef::Contract(Address::from_word(U256::from(n).into()));
    c
}
