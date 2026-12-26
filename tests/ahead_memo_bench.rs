//! Файл: tests/ahead_memo_bench.rs
//! Что делает: замер для записи 680-а (Х29), только ветка test/ahead-memo-bench: во сколько отпечаток состояния (signal_epoch
//! адаптера + поколение пулов монеты + поколение настроек, как core/signal_dex.rs) дешевле котировки едущей партии (ahead).
//! А — точки как в бою (total и ahead одновременно, ride_pair::together) с часами вокруг ahead и двух отпечатков.
//! Б — «подбор»: 8 пачек по 4 точки; как сейчас / память с нынешним отпечатком / память со счётчиками; блок не меняется,
//! меняется только голова раз в 450 мс, меняются голова и записанные состояния пулов. Память — опытный образец в этом файле.
//! Наборы: CAKE — 6 пулов (routes_2026-10-29, смена — routes_2026-10-30); запись t159 № 4 (Ethereum, один блок; смена —
//! состояния тех же пулов из № 5); она же × 6 — ОЦЕНКА роста: состояния записаны, адреса копий условные.
//! Проверок времени нет: числа читаются из журнала (строки «МЕМО»).
//! Кто вызывает: .github/workflows/ahead-memo-bench.yml. От чего зависит: tests/{ride_680_common, route_common, cands_common}.

mod cands_common;
mod ride_680_common;
mod route_common;
mod upper_common;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::costs_quote::fetch;
use arb::core::ride_pair::together;
use arb::core::types::{Asset, PoolRef, Quote};
use arb::gateway::contract::Venue;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::{send, signal_epoch};

use ride_680_common::{Stand, as_point, cake, d, dex_set, stand_of};

const DEBUG: bool = cfg!(debug_assertions);
const PAR: usize = 4;
const BATCHES: usize = 8;
const BLOCK: Duration = Duration::from_millis(450);
/// Сколько мерить один случай и не меньше скольких кругов.
const SPAN: Duration = Duration::from_millis(if DEBUG { 2_000 } else { 5_000 });
const MIN: usize = if DEBUG { 3 } else { 12 };

fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "МЕМО {line}");
}

fn us(v: &mut [f64], pct: usize) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get((v.len() * pct / 100).min(v.len().saturating_sub(1))).copied().unwrap_or(f64::NAN)
}

fn mp(v: &mut [f64]) -> String {
    format!("медиана {:.1} p95 {:.1}", us(v, 50), us(v, 95))
}

/// Время процессора этого потока, мкс (без вытеснения).
fn cpu_us() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: указатель на свою структуру, часы потока есть в Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 * 1e6 + t.tv_nsec as f64 / 1e3
}

struct Bench {
    st: Stand,
    venue: BscDex,
    coin: Address,
    tokens: Vec<Address>,
    off: Decimal,
    points: Vec<Decimal>,
    /// Два записанных состояния тех же пулов: чётный и нечётный блок.
    flip: [Vec<Entry>; 2],
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Now,
    Full,
    Cheap,
}

impl Bench {
    /// Нынешний отпечаток целиком (core/signal_dex.rs).
    fn full(&self) -> Option<String> {
        let e = self.venue.signal_epoch(&self.st.dir.asset)?;
        let g = self.st.core.inner.quote_cache.lock().unwrap().generation(&self.st.dir.sell_on, self.coin);
        Some(format!("{e}|{g}|{}", self.st.core.inner.deps.settings.generation()))
    }

    /// Точный перечень поколений пулов тех же пар без строк (без проверок, глубины и налогов).
    fn gens(&self) -> Vec<(u64, bool)> {
        let mut out = vec![];
        for (i, a) in self.tokens.iter().enumerate() {
            for b in &self.tokens[i + 1..] {
                out.extend(self.st.p.registry.pair_stamp(*a, *b));
                out.extend(self.st.p.registry.pair_stamp(*b, *a));
            }
        }
        out
    }

    /// Только счётчики: голова, газ, версия реестра, итоги проверок, настройки адаптера и ядра, сборки и снимок графа, расчёты
    /// глубины, список промежуточных.
    fn cheap(&self) -> Option<[u64; 10]> {
        let p = &self.st.p;
        let head = p.heads.latest()?.number;
        let (at, gas) = p.gas.known()?;
        (at == head).then(|| {
            [
                head,
                gas.to::<u64>(),
                p.registry.version(),
                p.checks.generation(),
                p.ctx.settings.generation(),
                self.st.core.inner.deps.settings.generation(),
                p.registry.graph_cache().builds(),
                p.registry.graph_cache().bg().load().map_or(0, |s| s.seq),
                p.registry.depth().calcs(),
                p.mids.active(&p.ctx).iter().fold(0, |h: u64, m| (h * 31) % 1_000_000_007 + m.address.0.iter().fold(0u64, |x, b| (x * 131 + u64::from(*b)) % 1_000_000_007) % 1_000_000_007),
            ]
        })
    }

    fn key(&self, m: Mode) -> Option<String> {
        match m {
            Mode::Now => None,
            Mode::Full => self.full(),
            Mode::Cheap => self.cheap().map(|k| format!("{k:?}")),
        }
    }

    async fn sell(&self, qty: Decimal) -> Quote {
        Box::pin(fetch(&self.st.core, &self.st.dir, true, qty, None)).await.unwrap_or_else(|e| panic!("{qty}: {e:?}"))
    }

    async fn head(&self, n: u64, pools: bool) {
        let p = &self.st.p;
        if pools {
            for e in &self.flip[(n % 2) as usize] {
                p.registry.put(e.clone());
            }
        }
        let now = u64::try_from(Utc::now().timestamp_millis()).unwrap();
        p.heads.remember_time(n, BlockTime { secs: now / 1000, millis: now });
        p.heads.observe(n);
        // Как фоновый прогрев quote/warm.rs: цена газа новой головы.
        p.gas.wei(&p.ctx, &p.heads).await.unwrap();
    }
}

#[derive(Default)]
struct Took {
    ahead: Vec<f64>,
    total: Vec<f64>,
    one: Vec<f64>,
    two: Vec<f64>,
    two_cpu: Vec<f64>,
    gens: Vec<f64>,
    cheap: Vec<f64>,
}

fn clock<T>(f: impl FnOnce() -> T) -> (f64, f64, T) {
    let (t, c) = (Instant::now(), cpu_us());
    let r = std::hint::black_box(f());
    (t.elapsed().as_secs_f64() * 1e6, cpu_us() - c, r)
}

/// Точка с часами: отпечаток, пара котировок, отпечаток.
async fn clocked(b: &Bench, qty: Decimal) -> [f64; 7] {
    let (a, ac, s0) = clock(|| b.full());
    assert!(s0.is_some(), "отпечатка нет");
    let timed = async |q: Decimal| {
        let t = Instant::now();
        b.sell(q).await;
        Ok::<_, ()>(t.elapsed().as_secs_f64() * 1e6)
    };
    let (total, ahead) = together(Box::pin(timed(qty + b.off)), Box::pin(timed(b.off))).await.unwrap();
    let (z, zc, _) = clock(|| b.full());
    let (g, _, _) = clock(|| b.gens());
    let (c, _, _) = clock(|| b.cheap());
    [ahead, total, a, a + z, ac + zc, g, c]
}

async fn part_a(b: &Arc<Bench>, name: &str, dirs: usize) {
    let end = Instant::now() + SPAN;
    let jobs: Vec<_> = (0..dirs)
        .map(|k| {
            let b = b.clone();
            tokio::spawn(async move {
                let (mut out, mut n) = (vec![], 0);
                while n < MIN || Instant::now() < end {
                    let pts = (0..PAR).map(|i| clocked(&b, b.points[(n * PAR + i + k) % b.points.len()]));
                    out.extend(as_point(futures_util::future::join_all(pts)).await);
                    n += 1;
                }
                out
            })
        })
        .collect();
    let mut t = Took::default();
    for j in jobs {
        for [a, tot, o, w, wc, g, c] in j.await.unwrap() {
            t.ahead.push(a);
            t.total.push(tot);
            t.one.push(o);
            t.two.push(w);
            t.two_cpu.push(wc);
            t.gens.push(g);
            t.cheap.push(c);
        }
    }
    let (med, p95, cpu95) = (us(&mut t.ahead, 50), us(&mut t.two, 95), us(&mut t.two_cpu, 95));
    say(&format!(
        "А | {name} | направлений {dirs} | точек {} | мкс: ahead {} | total {} | отпечаток {} | два {} | два (процессор) {} | поколения {} | счётчики {} | p95 двух / медиана ahead = {:.1} % (процессор {:.1} %)",
        t.ahead.len(), mp(&mut t.ahead), mp(&mut t.total), mp(&mut t.one), mp(&mut t.two), mp(&mut t.two_cpu), mp(&mut t.gens), mp(&mut t.cheap),
        p95 / med * 100.0, cpu95 / med * 100.0
    ));
}

/// Память одного подбора: отпечаток → ahead; замок tokio — один вычислитель на всех.
#[derive(Default)]
struct Memo(tokio::sync::Mutex<Option<(String, Quote)>>);

#[derive(Default)]
struct Count {
    hit: AtomicU64,
    miss: AtomicU64,
    redo: AtomicU64,
    blind: AtomicU64,
}

async fn remembered(b: &Bench, mode: Mode, memo: &Memo, n: &Count, qty: Decimal) {
    let s0 = b.key(mode);
    let ahead = async {
        let Some(k) = s0.clone() else {
            n.blind.fetch_add(1, Relaxed);
            return Ok(b.sell(b.off).await);
        };
        let mut m = memo.0.lock().await;
        if let Some((x, q)) = m.as_ref()
            && *x == k
        {
            n.hit.fetch_add(1, Relaxed);
            return Ok(q.clone());
        }
        n.miss.fetch_add(1, Relaxed);
        let q = b.sell(b.off).await;
        if b.key(mode).as_ref() == Some(&k) {
            *m = Some((k, q.clone()));
        }
        Ok::<_, ()>(q)
    };
    let total = async { Ok(b.sell(qty + b.off).await) };
    std::hint::black_box(together(Box::pin(total), Box::pin(ahead)).await.unwrap());
    if s0.is_some() && b.key(mode) != s0 {
        n.redo.fetch_add(1, Relaxed);
        std::hint::black_box(b.sell(b.off).await);
    }
}

/// Один «подбор»: 8 пачек по 4 точки. Возвращает: мс.
async fn search(b: Arc<Bench>, mode: Mode, n: Arc<Count>) -> f64 {
    let (t, memo) = (Instant::now(), Memo::default());
    as_point(async {
        for part in b.points.chunks(PAR) {
            let pts = part.iter().map(|q| async {
                if mode == Mode::Now {
                    let one = async |q: Decimal| Ok::<_, ()>(b.sell(q).await);
                    std::hint::black_box(together(Box::pin(one(*q + b.off)), Box::pin(one(b.off))).await.unwrap());
                } else {
                    remembered(&b, mode, &memo, &n, *q).await;
                }
            });
            futures_util::future::join_all(pts).await;
        }
    })
    .await;
    t.elapsed().as_secs_f64() * 1e3
}

async fn part_b(b: &Arc<Bench>, name: &str, dirs: usize, blocks: &str) {
    let stop = Arc::new(AtomicBool::new(blocks == "блок не меняется"));
    let ticker = {
        let (b, stop, pools) = (b.clone(), stop.clone(), blocks == "голова и пулы");
        tokio::spawn(async move {
            while !stop.load(Relaxed) {
                tokio::time::sleep(BLOCK).await;
                let n = b.st.p.heads.latest().unwrap().number + 1;
                b.head(n, pools).await;
            }
        })
    };
    let modes = [Mode::Now, Mode::Full, Mode::Cheap];
    let counts: [Arc<Count>; 3] = Default::default();
    let mut took: [Vec<f64>; 3] = Default::default();
    let (start, mut round) = (Instant::now(), 0);
    while round < MIN || start.elapsed() < SPAN * 2 {
        for i in 0..3 {
            let v = (i + round) % 3;
            let jobs: Vec<_> = (0..dirs).map(|_| tokio::spawn(search(b.clone(), modes[v], counts[v].clone()))).collect();
            for j in jobs {
                took[v].push(j.await.unwrap());
            }
        }
        round += 1;
    }
    stop.store(true, Relaxed);
    ticker.await.unwrap();
    let base = us(&mut took[0], 50);
    let mut line = format!("Б | {name} | направлений {dirs} | {blocks} | подборов {} | мс: сейчас {}", took[0].len(), mp(&mut took[0]));
    for (v, what) in [(1, "память, нынешний отпечаток"), (2, "память, счётчики")] {
        let c = &counts[v];
        let g = |x: &AtomicU64| x.load(Relaxed);
        let all = (g(&c.hit) + g(&c.miss) + g(&c.blind)) as f64;
        let med = us(&mut took[v], 50);
        line += &format!(
            " | {what} {}, снято {:.1} % времени; ahead из памяти {:.1} %, посчитано {}, повторов {}, без отпечатка {}",
            mp(&mut took[v]), (1.0 - med / base) * 100.0, (g(&c.hit) as f64 - g(&c.redo) as f64) / all * 100.0, g(&c.miss), g(&c.redo), g(&c.blind)
        );
    }
    say(&line);
}

/// Записи всех пулов пар токенов набора.
fn pools_of(p: &Parts, tokens: &[Address]) -> BTreeMap<String, Entry> {
    let mut out = BTreeMap::new();
    for a in tokens {
        for b in tokens {
            for e in p.registry.by_pair(*a, *b) {
                out.insert(format!("{:?}", e.pool.reference), e);
            }
        }
    }
    out
}

fn mids(p: &Parts) -> Vec<Address> {
    p.mids.active(&p.ctx).iter().map(|m| m.address).collect()
}

/// Состояния пулов `now`, для которых в `later` записано другое состояние: до и после.
fn flips(now: &BTreeMap<String, Entry>, later: &BTreeMap<String, Entry>) -> [Vec<Entry>; 2] {
    let both = now.iter().filter_map(|(k, a)| later.get(k).map(|b| (a, b)));
    let diff = both.filter(|(a, b)| a.pool.state != b.pool.state);
    let (a, b): (Vec<_>, Vec<_>) = diff.map(|(a, b)| (a.clone(), b.clone())).unzip();
    [a, b]
}

fn moved(e: &Entry, copy: u8) -> Entry {
    let mut e = e.clone();
    if let PoolRef::Contract(a) = &mut e.pool.reference {
        a.0[0] ^= copy;
    }
    e
}

fn grid(top: &str) -> Vec<Decimal> {
    (1..=PAR * BATCHES).map(|i| d(top) * Decimal::from(i) / Decimal::from(PAR * BATCHES)).collect()
}

async fn bench(name: &str, p: Parts, asset: Asset, usdt: Address, off: &str, top: &str, flip: [Vec<Entry>; 2]) -> Arc<Bench> {
    let coin = asset.contract.unwrap();
    let tokens: Vec<Address> = [coin, usdt].into_iter().chain(mids(&p)).collect();
    let count = pools_of(&p, &tokens).len();
    // Места счёта — как на боте 25.12 (tests/ride_pair_latency_680.rs).
    let st = stand_of(&format!("memo-{count}"), "graph", (80, 8, 24), p.clone(), asset).await;
    dex_set(&p, "dex.route_max_hops", json!(3)).await;
    let b = Bench { venue: BscDex::of(st.p.clone()), st, coin, tokens, off: d(off), points: grid(top), flip };
    let q = as_point(b.sell(b.off)).await;
    let s = b.full().expect("отпечаток");
    say(&format!(
        "набор {name}: пулов {count}, меняет состояние {}, токенов {}, отпечаток {} знаков, ahead {} исполнимо {}, маршрут {} знаков",
        b.flip[0].len(), b.tokens.len(), s.len(), b.off, q.fillable_qty, format!("{:?}", q.route).len()
    ));
    Arc::new(b)
}

/// Из чего складывается отпечаток и ahead один, без нагрузки.
async fn alone(b: &Bench, name: &str) {
    let (mut ahead, mut parts) = (vec![], [const { Vec::<f64>::new() }; 6]);
    for _ in 0..if DEBUG { 20 } else { 200 } {
        let t = Instant::now();
        as_point(b.sell(b.off)).await;
        ahead.push(t.elapsed().as_secs_f64() * 1e6);
        let p = &b.st.p;
        for (v, t) in parts.iter_mut().zip([
            clock(|| b.full()).0,
            clock(|| signal_epoch::state(p, b.coin)).0,
            clock(|| signal_epoch::gate(p)).0,
            clock(|| send::planned_floor(&p.ctx)).0,
            clock(|| b.gens()).0,
            clock(|| b.cheap()).0,
        ]) {
            v.push(t);
        }
    }
    let names = ["отпечаток", "state", "gate", "минимум каналов", "поколения", "счётчики"];
    let parts: Vec<String> = names.iter().zip(parts.iter_mut()).map(|(n, v)| format!("{n} {}", mp(v))).collect();
    say(&format!("0 | {name} | один поток, мкс: ahead {} | {}", mp(&mut ahead), parts.join(" | ")));
}

/// Все части замера на одном наборе: без памяти набора путей и с ней.
async fn run(b: Arc<Bench>, name: &str) {
    for ttl in [None, Some(60_000)] {
        dex_set_opt(&b.st.p, ttl).await;
        let name = format!("{name}, набор путей {}", if ttl.is_some() { "в памяти 60 с" } else { "без памяти" });
        for _ in 0..3 {
            as_point(b.sell(b.off)).await;
        }
        alone(&b, &name).await;
        for dirs in [1, 3, 8] {
            part_a(&b, &name, dirs).await;
        }
        // Без оптимизации — только части 0 и А.
        for dirs in if DEBUG { vec![] } else { vec![1, 3, 8] } {
            for blocks in ["блок не меняется", "только голова", "голова и пулы"] {
                part_b(&b, &name, dirs, blocks).await;
            }
        }
    }
    // Что видят признаки: смена состояния одного пула.
    let (f, c) = (b.full(), b.cheap());
    let n = b.st.p.heads.latest().unwrap().number;
    let side = &b.flip[((n + 1) % 2) as usize];
    if let Some(e) = side.first() {
        b.st.p.registry.put(e.clone());
        say(&format!("видно | {name} | сменился один пул: отпечаток {}, счётчики {}", f != b.full(), c != b.cheap()));
    }
}

async fn dex_set_opt(p: &Parts, ttl: Option<u64>) {
    let at = arb::settings::scope::Scope::Venue("bsc_dex".into());
    p.ctx.settings.set("dex.route_paths_ttl_ms", at, ttl.map(|t| json!(t)), "тест").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn ahead_against_stamp() {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    say(&format!("сборка {}, ядер {cores}, точек в подборе {}", if DEBUG { "без оптимизации" } else { "release" }, PAR * BATCHES));
    {
        let p = route_common::parts().await;
        let later = route_common::parts_from("tests/data/routes_2026-10-30").await;
        let t = [route_common::CAKE, route_common::USDT, route_common::WBNB, route_common::BTCB];
        let flip = flips(&pools_of(&p, &t), &pools_of(&later, &t));
        let b = bench("CAKE", p, cake(), route_common::USDT, "5000", "6000", flip).await;
        run(b, "CAKE").await;
    }
    for copies in [1u8, 6] {
        let c = cands_common::load(Path::new("tests/data/t159_cands/ethereum/4")).await;
        let next = cands_common::load(Path::new("tests/data/t159_cands/ethereum/5")).await;
        let t: Vec<Address> = [c.pair.coin.0, c.pair.cash.0].into_iter().chain(mids(&c.parts)).collect();
        let own = pools_of(&c.parts, &t);
        let flip = flips(&own, &pools_of(&next.parts, &t));
        for k in 1..copies {
            for e in own.values() {
                cands_common::put(&c.parts, moved(e, k));
            }
        }
        let flip = flip.map(|v| (0..copies).flat_map(|k| v.iter().map(move |e| moved(e, k))).collect::<Vec<_>>());
        let name = format!("t159 № 4 × {copies}");
        let b = bench(&name, c.parts.clone(), c.pair.asset(), c.pair.cash.0, "23700", "23700", flip).await;
        run(b, &name).await;
    }
}
