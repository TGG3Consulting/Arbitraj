//! Файл: venues/bsc_dex/pools/depth_key.rs
//! Что делает: ключ кэша глубины пула (решение 73, pools/depth_book.rs): глубина пересчитывается, если сменилось
//! состояние пула (блок, logIndex последнего учтённого события), настройки глубины (полоса, порог, гистерезис) или
//! курс встречного токена к USDT — состояние пулов «промежуточная — USDT» (пул с BNB, решение 52).
//! Решение 301 (е2): состояние пула и пулов «промежуточная — USDT» — поколение состояния записи (Entry.state_gen,
//! pools/state_gen.rs) вместо (блок, logIndex): перечитанный на новом блоке пул без смены состояния ключ не меняет.
//! Поколение 0 (запись вне реестра) — ключ не совпадает ни с каким, глубина считается заново.
//! Решение 307: Prep отдаёт и сами пулы «промежуточная — USDT» (Rate) — перевод глубины в USDT берёт их отсюда, одним
//! чтением реестра на встречный токен вместо by_pair на каждый to_usdt; поколения в ключе — из тех же записей.
//! Кто вызывает: pools/depth_book.rs.
//! От чего зависит: registry.rs, depth_rate.rs, rate_held.rs (решение 640-б), tokens.rs, ctx.rs.
//! Настройки: нет (значения даёт вызывающий).

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use alloy_primitives::Address;
use rust_decimal::Decimal;

use super::super::ctx::Ctx;
use super::super::tokens::Tokens;
use super::rate_held::{self, Table};
use super::registry::{Entry, Registry};
use super::depth_rate;

/// Что посчитано и на чём: поколение состояния пула (решение 301 е2), настройки (полоса, порог, гистерезис) и
/// поколения пулов «промежуточная — USDT», по которым глубина переводится в USDT (пусто — встречный токен USDT).
#[derive(Debug, Clone)]
pub struct Key {
    state_gen: u64,
    band: Decimal,
    min: Decimal,
    hyst: Decimal,
    /// За `Arc` (решение 131): в одном построении графа ключи пулов с одним встречным токеном делят одну копию.
    rate: Arc<Vec<u64>>,
    /// Решение 640-б: курс — запись таблицы вселенной (rate_held.rs), метка — её поколение. Счётчики поколений у рынка и вселенной разные,
    /// поэтому вид входит в сравнение.
    held: bool,
    /// Ревью №1 (P): false — ключ помечен устаревшим (Book::invalidate): не равен никакому.
    fresh: bool,
}

/// Равенство ключей: поколение 0 (запись вне реестра) не равно никакому — такая глубина всегда считается заново.
impl PartialEq for Key {
    fn eq(&self, o: &Key) -> bool {
        self.fresh
            && o.fresh
            && self.state_gen != 0
            && self.state_gen == o.state_gen
            && self.band == o.band
            && self.min == o.min
            && self.hyst == o.hyst
            && self.held == o.held
            && self.rate == o.rate
    }
}

impl Key {
    /// Ключ пула `e` при настройках полосы, порога и гистерезиса. Ошибок нет.
    pub fn new(
        ctx: &Ctx,
        reg: &Registry,
        tokens: &Tokens,
        e: &Entry,
        band: Decimal,
        min: Decimal,
        hyst: Decimal,
    ) -> Key {
        Key {
            state_gen: e.state_gen,
            band,
            min,
            hyst,
            rate: Arc::new(rate_key(ctx, reg, tokens, e)),
            held: false,
            fresh: true,
        }
    }

    /// Поколение состояния пула, на котором посчитан ключ (ревью №1 M). Ошибок нет.
    pub fn state_gen(&self) -> u64 {
        self.state_gen
    }

    /// Посчитан ли ключ на более новом: состоянии пула, а при том же состоянии — на более новой записи курса (640-б). Ошибок нет.
    pub fn newer(&self, o: &Key) -> bool {
        self.state_gen > o.state_gen || (self.state_gen == o.state_gen && self.held && o.held && self.rate > o.rate)
    }

    /// Пометить ключ устаревшим (ревью №1 P, Book::invalidate). Ошибок нет.
    pub fn invalidate(&mut self) {
        self.fresh = false;
    }
}

/// Состояние пулов «промежуточная — USDT» (решение 52), по которым глубина переводится в USDT: их поколения (решение
/// 301 е2; достоверность входит в поколение). Встречный токен — USDT или USDT не известен — пусто. Ошибок нет.
fn rate_key(ctx: &Ctx, reg: &Registry, tokens: &Tokens, e: &Entry) -> Vec<u64> {
    let Ok(usdt) = tokens.usdt(ctx) else {
        return Vec::new();
    };
    if e.usdt == usdt {
        return Vec::new();
    }
    // Решение 129: отметки без копирования записей пулов (раньше — копия каждого пула «промежуточная — USDT» с картой
    // тиков на каждый пул с промежуточной монетой при каждом построении графа).
    let mut v = reg.pair_marks(e.usdt, usdt);
    if let Some(w)=super::super::quote::rate::wrapped_bridge(ctx,usdt,e.usdt){
        for (a,b) in [(e.usdt,w),(w,e.usdt),(usdt,w),(w,usdt)]{v.extend(reg.pair_marks(a,b));}
    }
    v.sort_unstable();
    v
}

/// Курс встречного токена и мост — depth_rate.rs (вынесены решением 640-б; прежний путь сохранён).
pub use super::depth_rate::{Bridge, Rate};

/// Подготовка к расчёту ключей многих пулов подряд (решение 131: построение графа маршрутов считает ключ КАЖДОГО пула
/// реестра): настройки глубины прочитаны один раз, USDT — один раз, пулы «встречный токен — USDT» с их поколениями —
/// один раз на встречный токен, а не на пул (решение 307: и для перевода в USDT, а не by_pair на каждый to_usdt).
/// Ключ — тот же, что у Key::new.
pub struct Prep {
    pub band: Decimal,
    pub min: Decimal,
    pub hyst: Decimal,
    usdt: Option<Address>,
    bridge:Option<(Address,Vec<Address>)>,
    rates: RefCell<HashMap<Address, Rate>>,
    /// Решение 640-б: вселенная с курсом с шагом — таблица удержанных курсов, одна на всю подготовку (берётся при первом курсе).
    wide: bool,
    table: OnceCell<Arc<Table>>,
}

impl Prep {
    /// Принимает: окружение, токены, настройки глубины (проверены вызывающим). Ошибок нет.
    pub fn new(ctx: &Ctx, tokens: &Tokens, band: Decimal, min: Decimal, hyst: Decimal) -> Prep {
        Prep {
            band,
            min,
            hyst,
            usdt: tokens.usdt(ctx).ok(),
            bridge:super::super::quote::rate::bridge_settings(ctx),
            rates: RefCell::default(),
            wide: rate_held::rule(ctx).is_some(),
            table: OnceCell::new(),
        }
    }

    /// Та же подготовка на данной таблице (потоки полной сборки — одно поколение курса на всю сборку). Ошибок нет.
    pub fn on(self, table: Option<Arc<Table>>) -> Prep {
        if let Some(t) = table {
            let _ = self.table.set(t);
        }
        self
    }

    /// Таблица удержанных курсов этой подготовки. None — курс с шагом не включён. Ошибок нет.
    pub fn table(&self, reg: &Registry) -> Option<&Arc<Table>> {
        self.wide.then(|| self.table.get_or_init(|| reg.depth().held().table()))
    }

    /// Ключ пула `e` (как Key::new). Ошибок нет.
    pub fn key(&self, reg: &Registry, e: &Entry) -> Key {
        let rate = self.rate(reg, e);
        let held = rate.as_ref().is_some_and(|r| r.rest.is_some());
        Key {
            state_gen: e.state_gen,
            band: self.band,
            min: self.min,
            hyst: self.hyst,
            rate: rate.map(|r| r.marks).unwrap_or_default(),
            held,
            fresh: true,
        }
    }

    /// Решение 307: пулы «встречный токен пула — USDT» этой подготовки (берутся один раз на встречный токен).
    /// None — встречный токен и есть USDT или USDT не известен (тогда курс не нужен или считается как раньше).
    /// Ошибок нет.
    pub fn rate(&self, reg: &Registry, e: &Entry) -> Option<Rate> {
        let usdt = self.usdt?;
        if e.usdt == usdt {
            return None;
        }
        if let Some(r) = self.table(reg).and_then(|t| t.rate(usdt, e.usdt)) {
            return Some(r);
        }
        let make = || depth_rate::live(reg, e.usdt, usdt, self.bridge.as_ref(), self.wide);
        let got = self.rates.borrow_mut().entry(e.usdt).or_insert_with(make).clone();
        Some(got)
    }
}
