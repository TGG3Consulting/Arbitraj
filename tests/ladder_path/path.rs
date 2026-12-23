//! Файл: tests/ladder_path/path.rs
//! Что делает: путь пула вида с лесенкой до сделки (решение 605) — те же функции бота и в том же порядке, что на сервере:
//! прочитанный пул → влияние крючка (check/hooks_head.rs) → сверка с квотером (check/quoter_one.rs run_one) → проба
//! налога и газа (check/taxes.rs check_coin) → допуск стороны (quote/select.rs usable — его берут котировка и сделка;
//! «пустой пул» отказывает там же). И найденный пул launch_* по ключу справочника.
<<<<<<< HEAD
//! Кто вызывает: tests/ladder_path_{605,585,books}.rs. От чего зависит: scene.rs, arb::venues::bsc_dex. Моков нет.
||||||| 279aa8aca
//! Кто вызывает: tests/ladder_path_605.rs. От чего зависит: scene.rs, arb::venues::bsc_dex. Моков нет.
=======
//! Кто вызывает: tests/ladder_path_{605,585,launch}.rs. От чего зависит: scene.rs, arb::venues::bsc_dex. Моков нет.
>>>>>>> origin/arb/newfam

use alloy_primitives::{Address, I256, U256, aliases::I24};
use serde_json::{Value, json};

use arb::core::types::{PoolState, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::hooks_head::{self, Probe};
use arb::venues::bsc_dex::check::taxes::{Outcome, check_coin};
use arb::venues::bsc_dex::check::taxes_util::Sources;
use arb::venues::bsc_dex::check::{hook_store, quoter_one};
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{discover_v4, families};
use arb::venues::bsc_dex::quote::select;

use super::scene::Scene;

impl Scene {
    /// Настройка площадки сверх сцены. Паника — значение не принято.
    pub async fn set(&self, name: &str, value: Value) {
        let scope = Scope::Venue(self.net.place.id.into());
        self.parts.ctx.settings.set(name, scope, Some(value), "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }

    /// Промежуточная монета площадки в дополнение к обёртке нативной (встречный токен пары пула).
    pub async fn middle(&self, token: Address, ticker: &str) {
        self.set("dex.intermediate_tokens", json!([self.net.wrapped, token])).await;
        let mid = |address, t: &str| Mid { address, ticker: t.into() };
        self.parts.mids.set(vec![mid(self.net.wrapped, "WETH"), mid(token, ticker)]);
    }

    /// Причина, с которой сторона не допущена. Паника — сторона допущена.
    pub async fn refusal(&self, e: &Entry, side: Side) -> String {
        let p = &self.parts;
        let dec = p.tokens.decimals(&p.ctx, self.net.cash).await.unwrap();
        let Err(why) = select::usable(&p.quoting(), e, side, dec) else { panic!("{} {side:?}: допуск", e.ticker) };
        println!("{} {side:?}: {why}", e.ticker);
        why
    }

    /// Первые шаги пути: загрузка, крючок, сверка с квотером обеих сторон. Паника — шаг не пройден.
    pub async fn verified(&self, e: &Entry) {
        let (p, r) = (&self.parts, &e.pool.reference);
        let sides = match &e.pool.state {
            PoolState::OraclePmm(d) => [d.ladder_quote_in.len(), d.ladder_base_in.len()],
            PoolState::Levels(b) => [e.usdt, e.coin].map(|t| b.sides[b.side(t).expect("монета книги")].len()),
            _ => panic!("состояние — не лесенка и не книга"),
        };
        println!("загрузка: покупка {} точек, продажа {} точек, крючок {:?}", sides[0], sides[1], e.pool.hooks);
        assert!(sides.iter().all(|n| *n > 0), "сторона пуста");
        match hooks_head::probe(&self.pools, e).await {
            Probe::NoHook => println!("крючок: пробы не требует"),
            Probe::Keep(why) => panic!("крючок: не измерен: {why}"),
            Probe::Got(pc, wait, block) => {
                println!("крючок: {:?}, ждёт {wait:?}, блок {block:?}", pc.impact);
                assert!(hook_store::put_head(&p.checks, r, block.expect("блок пробы крючка"), &pc, wait));
            }
        }
        let sum = quoter_one::run_one(&self.pools, r, false, None).await;
        println!("сверка: {sum:?}");
        let q = p.checks.pool(r).quoter;
        for s in [Side::Buy, Side::Sell] {
            assert_eq!(q.side(s), &Some(Ok(())), "сверка {s:?}: {:?}", q.note(s));
        }
    }

    /// Весь путь пула (см. шапку): печатает каждый шаг, возвращает газ сторон. Паника — шаг не пройден.
    pub async fn walk(&self, e: &Entry) -> [u64; 2] {
        self.verified(e).await;
        let (p, r) = (&self.parts, &e.pool.reference);
        let src = Sources::default();
        let (check, out) = check_coin(&p.ctx, &p.registry, &p.checks, &p.tokens, &src, &e.ticker, e.coin, self.net.cash, &p.heads).await;
        println!("проба: {out:?}; {:?}", p.checks.pool(r).taxes);
        assert!(matches!(out, Outcome::Known(_)), "проба: {:?}", check.wait);
        assert!(p.checks.pool(r).taxes.is_some(), "проба: налоги монеты — по другому пулу, этот не измерен");
        let dec = p.tokens.decimals(&p.ctx, self.net.cash).await.unwrap();
        [Side::Buy, Side::Sell].map(|s| {
            let u = select::usable(&p.quoting(), e, s, dec).unwrap_or_else(|why| panic!("допуск {s:?}: {why}"));
            println!("допуск {s:?}: газ {}, крючок {} %, налог {} %", u.gas, u.hook_pct, u.tax_pct);
            assert!(u.gas > 0);
            u.gas
        })
    }
}

/// Найденный пул launch_* по записи dex.launch_pool_keys (160 байт ABI ключа) — как его строит поиск пар.
pub fn launch(family: &'static families::Family, manager: Address, raw: &str) -> Found {
    let b = alloy_primitives::hex::decode(raw).unwrap();
    let word = |i: usize| &b[32 * i..32 * (i + 1)];
    let key = PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: Address::from_slice(&word(0)[12..]),
        currency1: Address::from_slice(&word(1)[12..]),
        fee: U256::from_be_slice(word(2)).to(),
        tick_spacing: I24::try_from(I256::from_be_bytes::<32>(word(3).try_into().unwrap()).as_i32()).unwrap(),
        hooks: Address::from_slice(&word(4)[12..]),
    });
    let spacing = I256::from_be_bytes::<32>(word(3).try_into().unwrap()).as_i32();
    discover_v4::from_key(family, manager, key.id(), key, Some(spacing), None)
}
