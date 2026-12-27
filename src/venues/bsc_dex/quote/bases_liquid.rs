//! Файл: venues/bsc_dex/quote/bases_liquid.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §4, Р5 — О-2 Тиграна; таблица A2, A4, Б3, Р3-Б2а) — курс базы круга
//! для DEX ↔ DEX по ЛЮБОЙ монете вселенной:
//! - ликвидные монеты сети — без новых настроек: якорь (расчётная монета, dex.settlement_contract), dex.native_wrapped,
//!   резервы кредиторов dex_dex.lenders (хабы волны 0 вселенной — pools/universe_waves.rs remember_hubs),
//!   валюта dex_dex.proceeds_token;
//! - путь от базы к якорю в пределах dex.route_max_hops есть — прежний usd_path.rs to_anchor без изменений (под сторожем);
//! - нет — СОСТАВНАЯ оценка: to_anchor с целью «ближайшая ликвидная монета» (своя лестница от неё, те же
//!   dex.route_max_hops) на СУММЕ (worst — наименьший среди первых пулов) × to_anchor этой ликвидной на полученной сумме;
//!   ближайшая — с наименьшим числом рёбер, при равенстве — с наименьшей оценкой (осторожно);
//! - fair (решение 690) — курс базы круга и натива: середина по глубине первых пулов вместо наименьшего выхода;
//! - нет пути ни к одной ликвидной — остров (Via::Island): круг не исполняется (cycle_bases.rs);
//! - базы отбора (A2, universe_select.rs; предел кругов — cycle_wait.rs BaseSet) = токены кассы (place_cash.rs held) ∪
//!   резервы кредиторов (хабы) ∪ dex_dex.base_tokens.
//!
//! Кто вызывает: quote/{cycle_bases, cycle_scan_uni}.rs, pools/{universe_select, universe_waves}.rs, quote/rate_uni.rs.
//! От чего зависит: quote/usd_path.rs (Ladder), pools/graph.rs, quote/cycle_rate.rs, num.rs, ctx.rs.
//! Настройки: dex.native_wrapped, dex_dex.proceeds_token, dex_dex.base_tokens, dex.route_max_hops [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::num;
use super::super::pools::graph::Graph;
use super::cycle_grade::{GOOD, WAIT};
use super::cycle_rate::Rates;
use super::usd_path::{Ladder, middle};

/// Решение 690: меньше стольких единиц якоря выход слишком груб для курса; сумма растёт в 1000 раз не больше STEPS раз.
const ROUGH: U256 = U256::from_limbs([10_000, 0, 0, 0]);
const STEPS: usize = 5;

/// Как оценена база: прямой путь к якорю, через ликвидную монету, остров.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Direct,
    Liquid(Address),
    Island,
}

/// Хабы волны 0 по площадкам (резервы кредиторов, обёртка натива, якорь).
static HUBS: LazyLock<Mutex<HashMap<&'static str, Vec<Address>>>> = LazyLock::new(Default::default);

/// Что делает: запомнить хабы прохода волн площадки (резервы кредиторов — без запроса к узлу при каждом проходе
/// циклов). Ошибок нет.
pub fn remember_hubs(venue: &'static str, hubs: &[Address]) {
    HUBS.lock().unwrap_or_else(|p| p.into_inner()).insert(venue, hubs.to_vec());
}

/// Что делает: адрес валюты выручки из dex_dex.proceeds_token («ТИКЕР адрес»). None — не задана или не разобрана.
/// Ошибок нет.
pub fn proceeds_token(ctx: &Ctx) -> Option<Address> {
    ctx.text("dex_dex.proceeds_token").ok()?.split_whitespace().nth(1)?.parse().ok()
}

/// Что делает: ликвидные монеты сети (см. шапку): якорь первым, без повторов. Принимает: окружение, якорь. Ошибок нет.
pub fn list(ctx: &Ctx, anchor: Address) -> Vec<Address> {
    let hubs = HUBS.lock().unwrap_or_else(|p| p.into_inner()).get(ctx.place.id).cloned().unwrap_or_default();
    let mut out = vec![anchor];
    let more = ctx.addr("dex.native_wrapped").ok().into_iter().chain(hubs).chain(proceeds_token(ctx));
    for t in more {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// Что делает: базы отбора (A2, см. шапку): касса ∪ хабы (резервы кредиторов) ∪ dex_dex.base_tokens. Принимает:
/// окружение, токены кассы. Ошибок нет.
pub fn selection(ctx: &Ctx, cash: impl IntoIterator<Item = Address>) -> Vec<Address> {
    let listed = ctx.settings.addresses("dex_dex.base_tokens", ctx.at()).unwrap_or_default();
    let hubs = HUBS.lock().unwrap_or_else(|p| p.into_inner()).get(ctx.place.id).cloned().unwrap_or_default();
    let all: HashSet<Address> = listed.into_iter().chain(hubs).chain(cash).collect();
    let mut v: Vec<Address> = all.into_iter().collect();
    v.sort();
    v
}

/// Ключ памяти исполнимости: (база, ступень суммы — одна значащая цифра).
pub type MemoKey = (Address, Option<Decimal>);

/// Рёбер до ликвидных монет, ближняя первой.
type Near = Arc<Vec<(usize, Address)>>;

/// Ликвидные монеты прохода (кроме якоря), у которых есть путь к якорю. Решение 696: лестница каждой строилась на весь граф в начале
/// прохода (1,8 с при 64 тыс. рёбер), а нужна только монете без пути к якорю — теперь по требованию.
pub struct Liquid {
    ladders: Mutex<HashMap<Address, Option<Arc<Ladder>>>>,
    /// Монета без пути к якорю → рёбер до ликвидных монет.
    close: Mutex<HashMap<Address, Near>>,
    /// Решение 690: ликвидные монеты и курсы прохода fair: (монета, сумма) → курс.
    near: Vec<Address>,
    fair: Mutex<HashMap<(Address, Decimal), Option<Decimal>>>,
    /// Решение 694: монеты, чей курс взят через пулы, ещё не прошедшие проверку; решение 697 — и какие пулы для этого проверить.
    doubt: Mutex<HashMap<Address, Vec<PoolRef>>>,
    /// Исполнимость составной базы в этом проходе (bases_convert.rs): (база, ступень суммы — одна значащая цифра) →
    /// причина «не исполняется» (None — да); суд М1: газ зависит от суммы.
    pub memo: Mutex<HashMap<MemoKey, Option<String>>>,
    /// Сколько проверок обмена выручки сделано в проходе и за какое время (bases_convert.rs blocked → told, итог прохода).
    pub spent: Mutex<(u64, Duration)>,
}

impl Liquid {
    /// Что делает: ликвидные монеты прохода (см. шапку). Принимает: окружение, лестницу якоря. Ошибок нет (монета без пути к якорю
    /// не берётся).
    pub fn new(ctx: &Ctx, anchor: &Ladder) -> Liquid {
        let near = list(ctx, anchor.anchor).into_iter().filter(|t| *t != anchor.anchor && anchor.reaches(*t)).collect();
        Liquid {
            ladders: Mutex::default(),
            close: Mutex::default(),
            near,
            fair: Mutex::default(),
            doubt: Mutex::default(),
            memo: Mutex::default(),
            spent: Mutex::default(),
        }
    }

    /// Рёбер от токена до каждой ликвидной монеты в пределах dex.route_max_hops, ближняя первой (граф без направлений: поиск от
    /// самого токена даёт то же расстояние, что лестница монеты). Ошибок нет: нет пути — пусто.
    fn close(&self, ctx: &Ctx, g: &Graph, t: Address) -> Near {
        if let Some(x) = self.close.lock().unwrap_or_else(|p| p.into_inner()).get(&t) {
            return x.clone();
        }
        let of = Ladder::new(ctx, g, t).ok();
        let mut v: Vec<_> = of.iter().flat_map(|l| self.near.iter().filter_map(|n| l.hops(*n).map(|h| (h, *n)))).collect();
        v.sort();
        let v = Arc::new(v);
        self.close.lock().unwrap_or_else(|p| p.into_inner()).insert(t, v.clone());
        v
    }

    /// Лестница ликвидной монеты — раз на проход. None — dex.route_max_hops не задана. Ошибок иных нет.
    fn ladder(&self, ctx: &Ctx, g: &Graph, t: Address) -> Option<Arc<Ladder>> {
        if let Some(x) = self.ladders.lock().unwrap_or_else(|p| p.into_inner()).get(&t) {
            return x.clone();
        }
        let x = Ladder::new(ctx, g, t).ok().map(Arc::new);
        self.ladders.lock().unwrap_or_else(|p| p.into_inner()).insert(t, x.clone());
        x
    }

    /// Что делает: как оценивается токен (см. шапку). Ошибок нет.
    pub fn via(&self, ctx: &Ctx, g: &Graph, anchor: &Ladder, t: Address) -> Via {
        if anchor.reaches(t) {
            return Via::Direct;
        }
        self.close(ctx, g, t).first().map_or(Via::Island, |(_, l)| Via::Liquid(*l))
    }

    /// Что делает: выход в якоре на `amount` единиц токена `t` (см. шапку). Принимает: окружение, граф, курсы прохода,
    /// лестницу якоря, (токен, единицы), worst. Возвращает: (единицы якоря, как оценено); None — остров или пути на этой
    /// сумме нет. Ошибок нет.
    pub fn to_anchor(
        &self,
        ctx: &Ctx,
        (g, rates, anchor): (&Graph, &Rates, &Ladder),
        (t, amount): (Address, U256),
        worst: bool,
    ) -> Option<(U256, Via)> {
        if anchor.reaches(t) {
            return anchor.to_anchor(ctx, g, rates, (t, amount), worst).map(|v| (v, Via::Direct));
        }
        let close = self.close(ctx, g, t);
        let best = close.first()?.0;
        let mut got: Option<(U256, Address)> = None;
        for (_, l) in close.iter().take_while(|x| x.0 == best) {
            let Some(lad) = self.ladder(ctx, g, *l) else { continue };
            let Some(mid) = lad.to_anchor(ctx, g, rates, (t, amount), worst) else { continue };
            let Some(out) = anchor.to_anchor(ctx, g, rates, (*l, mid), worst) else { continue };
            if got.is_none_or(|(x, _)| out < x) {
                got = Some((out, *l));
            }
        }
        got.map(|(v, l)| (v, Via::Liquid(l)))
    }

    /// Что делает: курс за 1 токен на сумме `amount` (целых токенов) и как оценено. Принимает: окружение, граф, курсы,
    /// лестницу якоря, decimals якоря, (токен, decimals, сумма), worst. None — остров или пути нет. Ошибок нет.
    pub fn price(
        &self,
        ctx: &Ctx,
        env: (&Graph, &Rates, &Ladder),
        anchor_dec: u8,
        (t, dec, amount): (Address, u8, Decimal),
        worst: bool,
    ) -> Option<(Decimal, Via)> {
        let units = num::to_units(amount, dec).filter(|u| !u.is_zero())?;
        let (out, via) = self.to_anchor(ctx, env, (t, units), worst)?;
        Some((num::to_decimal(out, anchor_dec)?.checked_div(amount)?, via))
    }

    /// Решение 694: курс монеты в этом проходе — только через непроверенные пулы. Ошибок нет.
    pub fn doubted(&self, t: Address) -> bool {
        self.doubt.lock().unwrap_or_else(|p| p.into_inner()).contains_key(&t)
    }

    /// Решение 697: пулы и монеты, проверка которых снимет сомнения прохода, — отбору проверок (cycle_wait.rs subjects). Ошибок нет.
    pub fn asks(&self) -> (HashSet<PoolRef>, HashSet<Address>) {
        let all = self.doubt.lock().unwrap_or_else(|p| p.into_inner());
        (all.values().flatten().cloned().collect(), all.iter().filter(|x| !x.1.is_empty()).map(|x| *x.0).collect())
    }

    /// Решение 690: курс базы круга за 1 токен — выход, на котором набирается половина глубины первых пулов (usd_path.rs each,
    /// middle), за проданные целые единицы. Прежний наименьший выход занижал курс кривым пулом (SKY на 22 %, RPL на 16 %), а у
    /// монеты с пустым пулом к якорю других пулов не видел (SLP дороже в 1,2–2,3 раза). Пути к якорю нет — составная оценка price.
    /// Принимает: как price. None — остров или пути нет. Ошибок нет.
    pub fn fair(
        &self,
        ctx: &Ctx,
        env: (&Graph, &Rates, &Ladder),
        anchor_dec: u8,
        (t, dec, amount): (Address, u8, Decimal),
    ) -> Option<Decimal> {
        let (g, rates, anchor) = env;
        if t == anchor.anchor {
            return Some(Decimal::ONE);
        }
        if !anchor.reaches(t) {
            return self.price(ctx, env, anchor_dec, (t, dec, amount), true).map(|x| x.0);
        }
        let known = self.fair.lock().unwrap_or_else(|p| p.into_inner()).get(&(t, amount)).copied();
        if let Some(x) = known {
            return x;
        }
        let count = |amount: Decimal, top: u8| {
            let units = num::to_units(amount, dec).filter(|u| !u.is_zero())?;
            let (out, _) = middle(anchor.each(ctx, g, rates, (t, units), (&self.near, top)))?;
            let x = num::to_decimal(out, anchor_dec)?.checked_div(num::to_decimal(units, dec)?)?;
            (x > Decimal::ZERO).then_some((x, out < ROUGH))
        };
        // Одна монета за миллионные доли доллара даёт ноль или несколько единиц якоря — сумма растёт, пока выход не станет точным.
        let run = |top: u8| {
            let (mut x, mut sum) = (None, amount);
            for _ in 0..STEPS {
                match count(sum, top) {
                    Some((v, rough)) => {
                        x = Some(v);
                        if !rough {
                            break;
                        }
                    }
                    None if x.is_some() => break,
                    None => {}
                }
                let Some(next) = sum.checked_mul(Decimal::ONE_THOUSAND) else { break };
                sum = next;
            }
            x
        };
        // Решение 694: сначала только через проверенные пулы; пути через них нет — ещё и через ждущие проверки.
        let x = run(GOOD).or_else(|| {
            let x = run(WAIT)?;
            let ask = anchor.firsts(ctx, g, rates, t, &self.near);
            self.doubt.lock().unwrap_or_else(|p| p.into_inner()).insert(t, ask);
            Some(x)
        });
        self.fair.lock().unwrap_or_else(|p| p.into_inner()).insert((t, amount), x);
        x
    }
}
