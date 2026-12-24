//! Файл: tests/ladder_path/rule.rs
//! Что делает: ход проверки «постоянное рынка — до смены своих настроек» (решение 612): чтения пула фоном и перед ордером со
//! счётом вопросов узлу, правка чужой и своей настройки. Кто вызывает: tests/market_rule_612.rs.
//! От чего зависит: scene.rs, node.rs (asked), arb::venues::bsc_dex::pools::{load, order_read}. Моков нет.

use alloy_primitives::Address;
use serde_json::{Value, json};

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::families::Family;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{load, order_read};

use super::scene::Scene;

const NOTE: &str = "решение 612: только проигрывание записи";

/// Сцена, найденный пул, его монета (тикер) и встречный токен.
pub struct Case(pub Scene, pub Found, pub &'static str, pub Address);

impl Case {
    /// Фоновое чтение пула. Возвращает: запись и число вопросов узлу. Паника — не прочитан.
    pub async fn background(&self) -> (Entry, usize) {
        let (p, was) = (&self.0.parts, self.0.node.asked());
        let got = load::entry(&p.ctx, &p.tokens, &p.registry, &self.1, self.2, self.3, self.0.node.block).await;
        (got.unwrap_or_else(|e| panic!("фон: {}", e.message)), self.0.node.asked() - was)
    }

    /// Чтение записи перед ордером: итог (причина отказа) и число вопросов узлу.
    pub async fn before_order(&self, e: &Entry) -> (Result<(), String>, usize) {
        let (p, was) = (&self.0.parts, self.0.node.asked());
        let got = order_read::refresh(&p.ctx, &p.tokens, &p.registry, e, self.0.node.block).await;
        (got.map(|_| ()).map_err(|e| e.message), self.0.node.asked() - was)
    }

    /// Правка настройки: поколение хранилища растёт. Паника — не принята.
    pub async fn set(&self, name: &str, scope: Scope, v: Value) {
        let all = &self.0.parts.ctx.settings;
        let was = all.generation();
        all.set(name, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(all.generation() > was, "{name}: поколение прежнее — проверять нечего");
    }

    /// Весь ход (см. шапку). Принимает: чужую настройку DEX этого вида и свою (имя, новое значение).
    pub async fn run(self, foreign: (&str, Value), own: (&str, Value)) {
        let Case(s, f, ticker, counter) = &self;
        let (p, dex) = (&s.parts, || Scope::Dex(f.family.id.into()));
        let e = s.put(f, ticker, *counter).await;
        let (_, warm) = self.background().await;
        let (got, order) = self.before_order(&e).await;
        println!("{}: фон {warm}, перед ордером {order}", f.family.id);
        assert!(got.is_ok() && order > 0, "{got:?}");

        self.set("check.probe_usdt", Scope::Venue(s.net.place.id.into()), json!("4")).await;
        self.set(foreign.0, dex(), foreign.1).await;
        assert_eq!(self.before_order(&e).await, (Ok(()), order), "чужая настройка: лишние вопросы перед ордером");
        assert_eq!(self.background().await.1, warm, "чужая настройка: постоянное перечитано");

        self.set(own.0, dex(), own.1).await;
        let (got, n) = self.before_order(&e).await;
        let why = got.expect_err("своя настройка сменилась, а чтение прошло");
        println!("отказ: {why}");
        assert!(why.contains("постоянное рынка ещё не прочитано") && n == 0, "{why}: вопросов {n}");
        let r = &f.reference;
        assert!(p.registry.holds().rereading(r) && !p.registry.get(r).unwrap().valid, "пул не ждёт фонового чтения");
        let (e, n) = self.background().await;
        assert!(n > warm, "своя настройка: постоянное не перечитано ({n} и {warm})");
        assert_eq!(self.background().await.1, warm, "постоянное перечитано дважды");
        assert_eq!(self.before_order(&e).await, (Ok(()), order), "после фонового чтения");
        s.node.finish(NOTE);
    }
}

/// Другая запись того же хеша — своё значение настройки сменилось, контракт тот же.
pub fn upper(hash: &Value) -> Value {
    json!(format!("0x{}", hash.as_str().unwrap()[2..].to_uppercase()))
}

/// Пул по ссылке — как его отдаёт проверка пары (pools/verify_woo.rs found).
pub fn found(family: &'static Family, reference: PoolRef, coin: Address, counter: Address) -> Found {
    let (token0, token1) = (coin.min(counter), coin.max(counter));
    Found { family, reference, token0, token1, coin, fee_pips: None, tick_spacing: None, bin_step: None, key: None, hooks: None }
}
