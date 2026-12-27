//! Файл: venues/bsc_dex/quote/usd_path.rs
//! Что делает: решения 564, 565 (С4, С5, F14; этап 5 DEX ↔ DEX, 4.2 проекта) — курс «токен X → якорь USD-монеты сети»
//! через пулы графа вселенной (любая база, не только USDT/WBNB):
//! - Ladder — расстояние (рёбер) каждого токена до якоря по графу, не дальше dex.route_max_hops (К23: своей настройки
//!   нет) — поиск в ширину от якоря, один раз на проход;
//! - to_anchor — выход в якоре на сумму `amount` токена X (на СУММЕ сделки, а не на «1 единице»): пути только «ближе к
//!   якорю» (каждый шаг — на одно ребро ближе), лучший выход по каждой вершине — точной математикой пулов
//!   (quote/pool_quote.rs swap, как quote/rate.rs; выход монотонен по входу — лучший выход в вершине даёт лучший путь);
//!   сторона пула, мелкая по книге глубины (глубина в полосе < dex.min_pool_liquidity_usd, решение 73), не берётся
//!   (F14); спящие и недостоверные пулы в граф не входят. Первое ребро перебирается отдельно: для ПРИБЫЛИ
//!   (worst = true) — наименьший выход среди путей через разные первые пулы (один кривой пул не завышает прибыль),
//!   для перевода ГАЗА (worst = false) — наибольший (курс натива выше — газ в базе дороже). Нет пути — None (С5: цикл
//!   только сигнал, без чистой прибыли).
//! - each / middle — решения 669, 690: выходы через каждый первый пул и тот из них, на котором набирается половина общей глубины
//!   (курс монет вселенной и базы круга, bases_liquid.rs fair): один кривой пул курса не двигает ни вниз, ни вверх;
//! - remember / last — курсы базы и натива последнего прохода (на сумме сигнала) по площадке: котировка цикла ядра
//!   (cycle_rates.rs) берёт их, если прямого пула «база — USD-монета» нет (любая база вселенной, С5), со сроком; замок — на
//!   вставку / копию двух чисел.
//!
//! Кто вызывает: quote/cycle_scan_uni.rs, quote/cycle_bases.rs, quote/cycle_rates.rs (запасной курс), pools/universe_fresh.rs (each).
//! От чего зависит: pools/graph.rs, quote/{pool_quote, cycle_rate}.rs, ctx.rs.
//! Настройки: dex.route_max_hops [bsc_dex]; через граф и книгу — dex.min_pool_liquidity_usd; через pool_quote —
//! dex.v2_fee_pct [вид пула V2].

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Instant, UNIX_EPOCH};

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::fast_hash::FastMap;
use super::super::pools::graph::Graph;
use super::cycle_grade::{GOOD, WAIT};
use super::cycle_rate::Rates;
use super::pool_quote;

/// Решение 697: столько пулов монеты без проверенного курса просят проверить за раз (следующие — когда эти получат итог).
const ASK: usize = 4;

/// Курсы последнего прохода: (площадка, база) → (база в USD-монете за 1, натив в USD-монете за 1, когда посчитаны).
type Last = Mutex<HashMap<(&'static str, Address), (Decimal, Decimal, Instant)>>;
static LAST: LazyLock<Last> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Запомнить курсы базы и натива прохода (см. шапку). Ошибок нет.
pub fn remember(venue: &'static str, base: Address, base_usd: Decimal, native_usd: Decimal) {
    LAST.lock().unwrap_or_else(|p| p.into_inner()).insert((venue, base), (base_usd, native_usd, Instant::now()));
}

/// Курсы базы и натива последнего прохода площадки и когда они посчитаны (срок — quote/cycle_rates.rs). None — проход эту
/// базу не оценивал. Ошибок нет.
pub fn last(venue: &'static str, base: Address) -> Option<(Decimal, Decimal, Instant)> {
    LAST.lock().unwrap_or_else(|p| p.into_inner()).get(&(venue, base)).copied()
}

/// Рёбра первого шага: номер и «к ликвидной монете на том же расстоянии».
type Firsts = Arc<Vec<(usize, bool)>>;

/// Расстояния токенов до якоря (рёбер графа).
pub struct Ladder {
    pub anchor: Address,
    dist: FastMap<Address, usize>,
    /// Решение 719: рёбра монеты, ведущие ближе к якорю, — раз на проход. У WETH рёбер десятки тысяч, а таких — единицы; прежде каждый
    /// курс перебирал все.
    ahead: Mutex<FastMap<Address, Arc<Vec<usize>>>>,
    /// То же вместе с рёбрами к ликвидным монетам на том же расстоянии (второе значение — такое ребро) — для each.
    beside: Mutex<FastMap<Address, Firsts>>,
}

impl Ladder {
    /// Что делает: поиск в ширину от якоря не дальше dex.route_max_hops. Ошибки: NotConfigured — настройка не задана.
    pub fn new(ctx: &Ctx, g: &Graph, anchor: Address) -> GatewayResult<Ladder> {
        let max = usize::try_from(ctx.int("dex.route_max_hops")?).unwrap_or(0);
        let mut dist = FastMap::default();
        dist.insert(anchor, 0usize);
        let mut q = VecDeque::from([anchor]);
        while let Some(u) = q.pop_front() {
            let d = dist[&u];
            if d >= max {
                continue;
            }
            for &i in g.edge_ids(u) {
                let v = g.edge(i).other(u);
                if let std::collections::hash_map::Entry::Vacant(e) = dist.entry(v) {
                    e.insert(d + 1);
                    q.push_back(v);
                }
            }
        }
        Ok(Ladder { anchor, dist, ahead: Mutex::default(), beside: Mutex::default() })
    }

    /// Рёбра от `u` на шаг ближе к якорю (решение 719). Ошибок нет: монеты нет — пусто.
    fn ahead(&self, g: &Graph, u: Address) -> Arc<Vec<usize>> {
        if let Some(x) = self.ahead.lock().unwrap_or_else(|p| p.into_inner()).get(&u) {
            return x.clone();
        }
        let d = self.dist.get(&u).copied().unwrap_or(0);
        let closer = |i: &usize| self.dist.get(&g.edge(*i).other(u)).is_some_and(|&n| n + 1 == d);
        let v = Arc::new(g.edge_ids(u).iter().copied().filter(closer).collect::<Vec<_>>());
        self.ahead.lock().unwrap_or_else(|p| p.into_inner()).insert(u, v.clone());
        v
    }

    /// Рёбра первого шага each в порядке графа (решение 719): ближе к якорю или к `near` на том же расстоянии (true). `near` у лестницы
    /// один на проход. Ошибок нет.
    fn beside(&self, g: &Graph, u: Address, near: &[Address]) -> Firsts {
        if let Some(x) = self.beside.lock().unwrap_or_else(|p| p.into_inner()).get(&u) {
            return x.clone();
        }
        let d = self.dist.get(&u).copied().unwrap_or(0);
        let kind = |&i: &usize| {
            let t = g.edge(i).other(u);
            let n = *self.dist.get(&t)?;
            let side = n == d && near.contains(&t);
            (side || n + 1 == d).then_some((i, side))
        };
        let v = Arc::new(g.edge_ids(u).iter().filter_map(kind).collect::<Vec<_>>());
        self.beside.lock().unwrap_or_else(|p| p.into_inner()).insert(u, v.clone());
        v
    }

    /// Есть ли путь от токена к якорю. Ошибок нет.
    pub fn reaches(&self, t: Address) -> bool {
        self.dist.contains_key(&t)
    }

    /// Решение 579, этап 3: расстояние токена до якоря (рёбер); None — пути нет. Ошибок нет.
    pub fn hops(&self, t: Address) -> Option<usize> {
        self.dist.get(&t).copied()
    }

    /// Что делает: выход в якоре на `amount` токена `from` (см. шапку). Принимает: окружение, граф, курсы прохода
    /// (стороны по книге), токен, сумму (единицы), worst — наименьший среди первых пулов (прибыль) или наибольший (газ).
    /// Возвращает: единицы якоря; None — пути нет. Ошибок нет.
    pub fn to_anchor(
        &self,
        ctx: &Ctx,
        g: &Graph,
        rates: &Rates,
        (from, amount): (Address, U256),
        worst: bool,
    ) -> Option<U256> {
        if from == self.anchor {
            return Some(amount);
        }
        let d0 = *self.dist.get(&from)?;
        let mut got: Option<U256> = None;
        for &i in g.edge_ids(from) {
            let Some(out) = self.step(ctx, g, rates, (i, from), amount, d0) else { continue };
            let next = g.edge(i).other(from);
            let Some(v) = self.descend(ctx, g, rates, next, out) else { continue };
            got = Some(match got {
                None => v,
                Some(x) if worst => x.min(v),
                Some(x) => x.max(v),
            });
        }
        got
    }

    /// Решение 669: выходы в якоре на `amount` токена `from` — отдельно через каждый его первый пул — и глубина этой стороны пула
    /// (USD, книга глубины; нет в книге — 0). Решение 690: первым шагом можно и к ликвидной монете `near` на том же расстоянии от
    /// якоря — иначе пустой пул «монета — USDT» закрывал собой глубокие пулы «монета — WETH». Решение 698: `top` — до какого
    /// яруса проверки верить пулам пути (side_trust.rs): GOOD или WAIT; плохие не берутся никогда. Принимает: как to_anchor,
    /// ликвидные монеты. Ошибок нет: пути нет — пусто.
    pub fn each(
        &self,
        ctx: &Ctx,
        g: &Graph,
        rates: &Rates,
        (from, amount): (Address, U256),
        (near, top): (&[Address], u8),
    ) -> Vec<(U256, Decimal)> {
        let Some(&d) = self.dist.get(&from) else { return Vec::new() };
        let one = |&(i, side): &(usize, bool)| {
            let next = g.edge(i).other(from);
            let out = self.trusted(ctx, g, rates, (i, from), amount, (if side { d + 1 } else { d }, top))?;
            let end = self.down(ctx, g, rates, (next, out), (top, true))?;
            Some((end, rates.side(g, i, from).map_or(Decimal::ZERO, |s| s.0)))
        };
        self.beside(g, from, near).iter().filter_map(one).collect()
    }

    /// Решение 697: самые глубокие пулы на пути от `from` к якорю, ещё не проверенные, — чтобы их проверили. Решение 720: по
    /// проверенным пулам поиск идёт дальше — ждать может и второй шаг («монета — WETH» проверен, «WETH — USDT» нет). На каждом шаге
    /// не больше ASK, раз в dex.quoter_check_s — следующие: пул, чья проверка не даёт итога, места не держит. Мелкие стороны курса не
    /// дают и не просятся. Ошибок нет: пути нет — пусто.
    pub fn firsts(&self, ctx: &Ctx, g: &Graph, rates: &Rates, from: Address, near: &[Address]) -> Vec<PoolRef> {
        let period = ctx.int("dex.quoter_check_s").ok().filter(|s| *s > 0);
        let now = UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
        let turn = period.map_or(0, |p| usize::try_from(now / p).unwrap_or(0));
        let (mut out, mut layer) = (Vec::new(), vec![from]);
        let mut seen: HashSet<Address> = HashSet::from([from]);
        while !layer.is_empty() {
            let (mut wait, mut next): (Vec<(Decimal, usize)>, Vec<Address>) = Default::default();
            for &u in &layer {
                let list = if u == from { self.beside(g, u, near).iter().map(|x| x.0).collect() } else { self.ahead(g, u).to_vec() };
                for i in list {
                    let side = rates.side(g, i, u);
                    if side.is_some_and(|s| !s.1) {
                        continue;
                    }
                    match rates.trust(ctx, g, i, u) {
                        WAIT => wait.push((side.map_or(Decimal::ZERO, |s| s.0), i)),
                        GOOD if seen.insert(g.edge(i).other(u)) => next.push(g.edge(i).other(u)),
                        _ => {}
                    }
                }
            }
            wait.sort_by(|a, b| b.cmp(a));
            let skip = (turn % wait.len().div_ceil(ASK).max(1)) * ASK;
            out.extend(wait.into_iter().skip(skip).take(ASK).map(|(_, i)| g.edge(i).entry.pool.reference.clone()));
            layer = next;
        }
        out
    }

    /// Шаг по ребру i от `from` (на одно ребро ближе к якорю, сторона не мелкая, обмен целиком). Ошибок нет: None — нет.
    fn step(&self, ctx: &Ctx, g: &Graph, rates: &Rates, at: (usize, Address), x: U256, d: usize) -> Option<U256> {
        self.trusted(ctx, g, rates, at, x, (d, WAIT))
    }

    /// step через пулы не хуже яруса `top` (решение 698). Ошибок нет: None — нет.
    fn trusted(
        &self, ctx: &Ctx, g: &Graph, rates: &Rates, (i, from): (usize, Address), x: U256, (d, top): (usize, u8),
    ) -> Option<U256> {
        if self.dist.get(&g.edge(i).other(from)).is_none_or(|&n| n + 1 != d) {
            return None;
        }
        self.swapped(ctx, g, rates, (i, from), x, top)
    }

    /// Обмен через ребро i не хуже яруса `top` целиком, расстояние до якоря не важно. Ошибок нет: None — нет.
    fn swapped(&self, ctx: &Ctx, g: &Graph, rates: &Rates, (i, from): (usize, Address), x: U256, top: u8) -> Option<U256> {
        if rates.side(g, i, from).is_some_and(|s| !s.1) || rates.trust(ctx, g, i, from) > top {
            return None;
        }
        let s = pool_quote::swap(ctx, &g.edge(i).entry, from, true, x).ok()?;
        (s.complete && !s.amount_out.is_zero()).then_some(s.amount_out)
    }

    /// Решение 720: расстояния лестницы проложены и по негодным пулам: плохой пул X — USDT ставит X рядом с якорем, и годный путь
    /// X — Y — USDT не рассматривался. Здесь — в обход: первый шаг в любую монету Y, второй — к якорю или к ликвидной `near`. Возвращает:
    /// выходы и глубину первого пула, как each. Ошибок нет: пути нет — пусто.
    pub fn around(
        &self, ctx: &Ctx, g: &Graph, rates: &Rates, (from, x): (Address, U256), (near, top): (&[Address], u8),
    ) -> Vec<(U256, Decimal)> {
        let depth = |i: usize, t: Address| rates.side(g, i, t).map_or(Decimal::ZERO, |s| s.0);
        let end = |t: Address, x: U256| {
            if t == self.anchor { Some(x) } else { middle(self.each(ctx, g, rates, (t, x), (near, top))).map(|m| m.0) }
        };
        let one = |&i: &usize| {
            let y = g.edge(i).other(from);
            let mid = self.swapped(ctx, g, rates, (i, from), x, top)?;
            if y == self.anchor || near.contains(&y) {
                return Some((end(y, mid)?, depth(i, from)));
            }
            let hub = |&&k: &&usize| g.edge(k).other(y) == self.anchor || near.contains(&g.edge(k).other(y));
            let last = |&k: &usize| Some((end(g.edge(k).other(y), self.swapped(ctx, g, rates, (k, y), mid, top)?)?, depth(k, y)));
            Some((middle(g.edge_ids(y).iter().filter(hub).filter_map(last).collect())?.0, depth(i, from)))
        };
        g.edge_ids(from).iter().filter_map(one).collect()
    }

    /// Лучший выход в якоре от вершины `from` с суммой `x` — слоями к якорю (лучший выход в каждой вершине). Ошибок нет.
    fn descend(&self, ctx: &Ctx, g: &Graph, rates: &Rates, from: Address, x: U256) -> Option<U256> {
        self.down(ctx, g, rates, (from, x), (WAIT, false))
    }

    /// descend через пулы не хуже яруса `top` (решение 698). `mid` (решение 720) — на каждом шаге не лучший выход, а середина по глубине,
    /// как на первом: иначе один щедрый пул WETH — USDT поднимал курс всех монет, идущих через WETH. Ошибок нет.
    fn down(&self, ctx: &Ctx, g: &Graph, rates: &Rates, (from, x): (Address, U256), (top, mid): (u8, bool)) -> Option<U256> {
        let mut layer: HashMap<Address, U256> = HashMap::from([(from, x)]);
        loop {
            if let Some(v) = layer.get(&self.anchor) {
                return Some(*v);
            }
            let mut next: HashMap<Address, Vec<(U256, Decimal)>> = HashMap::new();
            for (&u, &amt) in &layer {
                let d = *self.dist.get(&u)?;
                for &i in self.ahead(g, u).iter() {
                    if let Some(out) = self.trusted(ctx, g, rates, (i, u), amt, (d, top)) {
                        let depth = rates.side(g, i, u).map_or(Decimal::ZERO, |s| s.0);
                        next.entry(g.edge(i).other(u)).or_default().push((out, depth));
                    }
                }
            }
            if next.is_empty() {
                return None;
            }
            let one = |v: Vec<(U256, Decimal)>| if mid { middle(v).map(|m| m.0) } else { v.into_iter().map(|m| m.0).max() };
            layer = next.into_iter().filter_map(|(t, v)| one(v).map(|x| (t, x))).collect();
        }
    }
}

/// Выход, на котором набирается половина общей глубины (см. шапку), и сама общая глубина; глубин нет — средний по порядку и 0.
/// None — выходов нет. Ошибок нет.
pub fn middle(mut list: Vec<(U256, Decimal)>) -> Option<(U256, Decimal)> {
    let sum_of = |v: &[(U256, Decimal)]| v.iter().fold(Decimal::ZERO, |s, x| s.saturating_add(x.1));
    let depth = sum_of(&list);
    if list.iter().all(|x| x.1.is_zero()) {
        list.iter_mut().for_each(|x| x.1 = Decimal::ONE);
    }
    list.sort();
    let total = sum_of(&list);
    let mut sum = Decimal::ZERO;
    list.into_iter()
        .find(|x| {
            sum = sum.saturating_add(x.1);
            sum.saturating_mul(Decimal::TWO) >= total
        })
        .map(|x| (x.0, depth))
}
