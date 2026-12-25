//! Файл: tests/cycle_cap_common/mod.rs
//! Что делает: круги DEX ↔ DEX длины 2 и 3 от WETH, USDC и USDT по записанным парам Uniswap V2 Ethereum
//! (tests/data/universe_rate_640): точная формула пары по резервам записи, курс WETH — пара WETH — USDT.
//! Кто вызывает: tests/cycle_cap_664.rs. От чего зависит: arb::venues::bsc_dex::num.

use alloy_primitives::U256;
use arb::venues::bsc_dex::num::{to_decimal, to_units};
use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;

const HUBS: [(&str, u8); 3] = [
    ("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2", 18),
    ("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", 6),
    ("0xdac17f958d2ee523a2206206994597c13d831ec7", 6),
];

/// Пара записи: номера токенов и резервы.
pub struct Pair {
    pub t: [usize; 2],
    pub r: [U256; 2],
}

/// Круг: шаги (пара, сторона входа), знаки и курс базы в USD.
pub struct Loop<'a> {
    pub pairs: &'a [Pair],
    pub steps: Vec<(usize, usize)>,
    pub dec: u8,
    pub usd: Decimal,
}

impl Loop<'_> {
    /// Прибыль круга до газа в базе на входе x; None — вход меньше единицы токена.
    pub fn gain(&self, x: Decimal) -> Option<Decimal> {
        let q = to_units(x, self.dec).filter(|q| !q.is_zero())?;
        let out = self.steps.iter().fold(q, |x, &(k, i)| {
            let (r, z) = (&self.pairs[k].r, x * U256::from(997));
            z * r[1 - i] / (r[i] * U256::from(1000) + z)
        });
        Some(to_decimal(out, self.dec)? - to_decimal(q, self.dec)?)
    }

    /// Лучшая прибыль на плотной сетке по степеням, USD.
    pub fn dense(&self, cap: Decimal) -> Decimal {
        let at = |i: i32| cap * Decimal::from_f64(10f64.powf(f64::from(-i) / 40.0)).unwrap();
        (0..280).filter_map(|i| self.gain(at(i))).max().unwrap() * self.usd
    }
}

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("tests/data/universe_rate_640/{name}")).unwrap()
}

pub fn pairs() -> Vec<Pair> {
    let hex = |s: &str| U256::from_str_radix(s, 16).unwrap();
    let one = |l: &str| {
        let f: Vec<&str> = l.split(' ').collect();
        Pair { t: [f[1].parse().unwrap(), f[2].parse().unwrap()], r: [hex(f[3]), hex(f[4])] }
    };
    read("pairs.txt").lines().map(one).filter(|p| !p.r[0].is_zero() && !p.r[1].is_zero()).collect()
}

/// Все круги длины 2 и 3 от хабов с курсом выше 1.
pub fn loops(pairs: &[Pair]) -> Vec<Loop<'_>> {
    let text = read("tokens.txt");
    let tokens: Vec<&str> = text.lines().map(|l| l.split(' ').next().unwrap()).collect();
    let id = |a: &str| tokens.iter().position(|t| a.ends_with(t.trim_start_matches("0x"))).unwrap();
    let mut at: Vec<Vec<(usize, usize)>> = vec![Vec::new(); tokens.len()];
    for (k, p) in pairs.iter().enumerate() {
        at[p.t[0]].push((k, 0));
        at[p.t[1]].push((k, 1));
    }
    let (weth, usdt) = (id(HUBS[0].0), id(HUBS[2].0));
    let main = pairs.iter().find(|p| p.t == [weth, usdt]).unwrap();
    let eth = to_decimal(main.r[1], 6).unwrap() / to_decimal(main.r[0], 18).unwrap();
    let rate = |&(k, i): &(usize, usize)| {
        let f = |j: usize| pairs[k].r[j].to::<u128>() as f64;
        0.997 * f(1 - i) / f(i)
    };
    let mut out = Vec::new();
    for (hub, dec) in HUBS {
        let b = id(hub);
        let usd = if b == weth { eth } else { Decimal::ONE };
        let mut add = |steps: Vec<(usize, usize)>| {
            if steps.iter().map(rate).product::<f64>() > 1.0 {
                out.push(Loop { pairs, steps, dec, usd });
            }
        };
        for &one in &at[b] {
            for &two in at[pairs[one.0].t[1 - one.1]].iter().filter(|s| s.0 != one.0) {
                let end = pairs[two.0].t[1 - two.1];
                if end == b {
                    add(vec![one, two]);
                    continue;
                }
                let last = at[end].iter().filter(|s| s.0 != one.0 && s.0 != two.0);
                last.filter(|s| pairs[s.0].t[1 - s.1] == b).for_each(|&s| add(vec![one, two, s]));
            }
        }
    }
    out
}
