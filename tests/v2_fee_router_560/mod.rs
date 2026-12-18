//! Файл: tests/v2_fee_router_560/mod.rs (модуль набора tests/bsc_dex_quoter_261.rs — отдельный набор менял бы раскладку
//! частей CI, tests.yml)
//! Что делает: решение 560 — комиссия пары V2 по ответу роутера своей DEX, на записи узла BSC
//! (tests/data/v2_fee_router_2026-12-16/fixture.json, блок 139565901: три пары BabyDogeSwap — token0, token1,
//! getReserves, Router.getAmountsOut на трёх суммах в обе стороны и transactionFee роутера как эталон комиссии).
//! Здесь — общее для модулей: разбор записи (fixture), запись реестра пары из записанных ответов (entry), комиссия
//! пары по эталону записи (fee), окружение на SQLite с роутером DEX записи (ctx). Тесты — в модулях: proof (запрос и
//! разбор побайтно, отрезки, доказательство, горячий путь), rule (итог, ключ причины, слова «пара принимает обмен»),
//! replay (пакет на записанных ответах узла), registry (книга, реестр, решение прохода refresh_fees), sums (суммы из
//! настроек, allowed), universe (перенос 560, Т3: своя книга реестра вселенной DEX ↔ DEX).
//! Встречным токеном записи теста взят token0 пары («покупка» — token0 → token1): для доказательства стороны
//! равноправны.
//! Кто вызывает: tests/bsc_dex_quoter_261.rs (mod v2_fee_router_560).
//! От чего зависит: arb::venues::bsc_dex::pools::{families, registry}, tests/native_common (окружение на SQLite),
//! tests/data. Моков нет.

mod proof;
mod registry;
mod replay;
mod rule;
mod sums;
mod universe;

use std::collections::HashMap;

use alloy_primitives::{Address, U256};
use serde_json::{Value, json};

use arb::core::types::{Pool, PoolRef, PoolState, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::registry::Entry;

const FIXTURE: &str = "tests/data/v2_fee_router_2026-12-16/fixture.json";
/// Id DEX записи в настройках бота (область «DEX»); вид — v2_fork, как у живого бота.
pub const DEX: &str = "babydogeswap";

/// Записанный вызов Router.getAmountsOut: токен входа, вход, выход и данные вызова / ответа как записаны.
pub struct Quote {
    pub token_in: Address,
    pub amount: U256,
    pub out: U256,
    pub data: String,
    pub result: String,
}

/// Пара записи: адрес, токены, резервы, шесть ответов роутера и transactionFee роутера по сторонам (шкала 1e6 =
/// «остаётся после комиссии»; [token0 → token1, token1 → token0]).
pub struct Pair {
    pub name: String,
    pub addr: Address,
    pub tokens: [Address; 2],
    pub reserves: [U256; 2],
    pub quotes: Vec<Quote>,
    pub keep: [U256; 2],
}

/// Запись целиком: блок, роутер, пары и все записанные вызовы (контракт, данные) → ответ.
pub struct Fix {
    pub block: u64,
    pub router: Address,
    pub pairs: Vec<Pair>,
    pub calls: HashMap<(String, String), String>,
}

/// Слова ABI (32 байта) hex-строки без селектора. Ошибок нет (паника — запись не по форме).
fn words(hex: &str) -> Vec<U256> {
    let h = hex.trim_start_matches("0x");
    (0..h.len() / 64)
        .map(|i| U256::from_str_radix(&h[i * 64..(i + 1) * 64], 16).unwrap())
        .collect()
}

/// Слово ABI как адрес. Ошибок нет.
fn addr(w: U256) -> Address {
    Address::from_word(w.into())
}

/// Разбор записи узла. Ошибок нет (паника — файла нет или запись не по форме).
pub fn fixture() -> Fix {
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(FIXTURE).unwrap()).unwrap();
    let mut calls = HashMap::new();
    let mut pairs: Vec<Pair> = Vec::new();
    for r in doc["records"].as_array().unwrap() {
        let call = &r["request"]["params"][0];
        let (to, data) = (call["to"].as_str().unwrap(), call["data"].as_str().unwrap());
        let result = r["response"]["result"].as_str().unwrap();
        calls.insert((to.to_lowercase(), data.to_lowercase()), result.to_string());
        let name = r["pair"].as_str().unwrap();
        if pairs.last().is_none_or(|p| p.name != name) {
            pairs.push(Pair {
                name: name.to_string(),
                addr: r["pair_addr"].as_str().unwrap().parse().unwrap(),
                tokens: [Address::ZERO; 2],
                reserves: [U256::ZERO; 2],
                quotes: Vec::new(),
                keep: [U256::ZERO; 2],
            });
        }
        let p = pairs.last_mut().unwrap();
        let (sel, args, res) = (&data[..10], words(&data[10..]), words(result));
        match sel {
            "0x0dfe1681" => p.tokens[0] = addr(res[0]),
            "0xd21220a7" => p.tokens[1] = addr(res[0]),
            "0x0902f1ac" => p.reserves = [res[0], res[1]],
            "0xd06ca61f" => p.quotes.push(Quote {
                token_in: addr(args[3]),
                amount: args[0],
                out: res[3],
                data: data.to_string(),
                result: result.to_string(),
            }),
            // transactionFee(tokenIn, tokenOut, sender) роутера BabyDogeSwap — эталон теста, бот его не зовёт.
            "0x8377406c" => p.keep[usize::from(addr(args[0]) != p.tokens[0])] = res[0],
            other => panic!("неизвестный вызов записи: {other}"),
        }
    }
    Fix {
        block: doc["block"].as_u64().unwrap(),
        router: doc["router"].as_str().unwrap().parse().unwrap(),
        pairs,
        calls,
    }
}

/// Запись реестра пары из записанных ответов (token0, token1, getReserves) вида `kind` DEX записи. Ошибок нет.
pub fn entry(p: &Pair, kind: &str, block: u64) -> Entry {
    let family = families::make(DEX, kind).unwrap();
    Entry {
        family,
        pool: Pool {
            venue: VenueId("bsc_dex".into()),
            family: family.id.into(),
            kind: family.kind,
            reference: PoolRef::Contract(p.addr),
            token0: p.tokens[0],
            token1: p.tokens[1],
            fee_pips: None,
            tick_spacing: None,
            bin_step: None,
            hooks: None,
            state: PoolState::V2 {
                reserve0: p.reserves[0],
                reserve1: p.reserves[1],
            },
            block,
            received_at: chrono::Utc::now(),
        },
        ticker: p.name.clone(),
        coin: p.tokens[1],
        usdt: p.tokens[0],
        key: None,
        ticks: None,
        bins: None,
        synced_block: block,
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    }
}

/// Комиссия пары записи в долях 1e-6 по transactionFee роутера (обе стороны равны). Ошибок нет.
pub fn fee(p: &Pair) -> u32 {
    let [a, b] = p.keep;
    assert_eq!(a, b, "{}: комиссия одна на обе стороны", p.name);
    1_000_000 - a.to::<u32>()
}

/// Окружение на SQLite с роутером DEX записи (dex.router). Ошибок нет.
pub async fn ctx(tag: &str, f: &Fix) -> Ctx {
    let c = crate::native_common::ctx(tag).await;
    let router = Some(json!(f.router.to_string()));
    let scope = Scope::Dex(DEX.into());
    c.settings
        .set("dex.router", scope, router, "тест")
        .await
        .unwrap();
    c
}
