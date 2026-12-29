//! Файл: tests/deod_661_common/stand.rs
//! Что делает: ручки стенда решения 661 — настройки, правила пары, справочник монеты, σ, единицы, ордера и сделка из учёта.
//! Кто вызывает: tests/sell_split_*_661.rs, start.rs.
use std::sync::Arc;

use arb::core::Core;
use arb::core::deal::Deal;
use arb::core::registry::{CoinEntry, Presence};
use arb::core::types::*;
use arb::gateway::events::MarketEvent;
use arb::settings::value::Scope;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::shop::{Reply, Shop};
use super::{COIN, asset, d, pair, v};

pub struct Stand {
    pub core: Core,
    pub bingx: Shop,
    pub polo: Shop,
    pub dex: Shop,
}

/// Сеть монеты у биржи (вывод открыт — `open`).
fn info(venue: &str, open: bool) -> CoinNetworkInfo {
    CoinNetworkInfo {
        venue: v(venue),
        asset: asset(),
        network: "BEP20".into(),
        deposit_enabled: true,
        withdraw_enabled: open,
        withdraw_fee: Some(d("33")),
        withdraw_fee_pct: None,
        use_net_withdrawal_budget: false,
        withdraw_min: Some(d("304.56")),
        withdraw_max: None,
        deposit_min: Some(Decimal::ONE),
        deposit_confirmations: None,
        withdraw_precision: None,
        withdraw_step: None,
        updated_at: Utc::now(),
    }
}

impl Stand {
    pub async fn set(&self, name: &str, venue: Option<&str>, val: Value) {
        let scope = venue.map_or(Scope::Global, |x| Scope::Venue(x.into()));
        let s = &self.core.inner.deps.settings;
        s.set(name, scope, Some(val), "тест").await.unwrap();
    }

    pub async fn unset(&self, name: &str) {
        let s = &self.core.inner.deps.settings;
        s.set(name, Scope::Global, None, "тест").await.unwrap();
    }

    /// Правила пары на биржах стенда.
    pub fn pairs(&self, max: Option<&str>) {
        for x in ["bingx", "poloniex"] {
            let ev = MarketEvent::SpotPairs {
                venue: v(x),
                tickers: vec![COIN.into()],
                pairs: vec![pair(max)],
                loaded_at: Utc::now(),
                cut: vec![],
            };
            self.core.inner.market.write().unwrap().apply(ev);
        }
    }

    /// Справочник: где монета есть, открыт ли вывод с bingx.
    pub fn coins(&self, open: bool, venues: &[&str]) {
        let presence = venues.iter().map(|x| {
            let dex = *x == "bsc_dex";
            Presence {
                venue: v(x),
                ticker: COIN.into(),
                network: Some("BEP20".into()),
                can_receive: true,
                can_send: dex || open,
                can_buy: true,
                can_sell: true,
                excluded: vec![],
                info: (!dex).then(|| info(x, open)),
                via: None,
                more: vec![],
                base_off: vec![],
            }
        });
        let rows = vec![CoinEntry {
            asset: asset(),
            presence: presence.collect(),
            block: None,
            problem: None,
            wait: None,
            cex_cex: None,
            cex_cex_off: vec![],
            cex_cex_deny: vec![],
        }];
        let i = &self.core.inner;
        *i.tickers.write().unwrap() = arb::core::ticker_index::index_of(&rows);
        i.coins.write().unwrap().live = Arc::new(rows);
        let mut nets = i.networks.write().unwrap();
        for x in ["bingx", "poloniex"] {
            nets.insert(v(x), Arc::new(vec![info(x, open)]));
        }
    }

    /// Единицы монеты подтверждены (как после сверки перевода): без этого оценка цели перегона — «нет подтверждённого
    /// снимка единиц». Снимок стенду не прочитать (узла нет), поэтому адрес монеты ставится котируемым — единицы 1:1.
    pub fn units_known(&self) {
        *self.core.inner.usdt.write().unwrap() = Ok(asset().contract.unwrap());
    }

    /// Настройки стенда будят фоновую пересборку справочника (core/rebuild.rs), она стирает монету стенда: ставим её снова, пока
    /// пересборка не отработала. После этого настройки не менять. Звать до запуска сделки; стенд — both (deals.rs).
    pub async fn settled(&self) {
        let live = || self.core.inner.coins.read().unwrap().live.clone();
        let (mut mine, mut quiet) = (live(), 0);
        while quiet < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let known = self.core.inner.usdt.read().unwrap().as_ref().ok() == asset().contract.as_ref();
            if known && Arc::ptr_eq(&mine, &live()) {
                quiet += 1;
                continue;
            }
            self.coins(true, &["bingx", "bsc_dex"]);
            self.units_known();
            (mine, quiet) = (live(), 0);
        }
    }

    /// σ продажи на `to` за последние 10 минут — ряд цен составлен тестом (±0,3 % раз в 10 с), время в пути 16 с.
    pub async fn sigma(&self, to: &str) {
        self.set("profit.sigma_window_min", None, json!(60)).await;
        self.set("profit.price_move_k", None, json!("1")).await;
        self.set("profit.transit_mode", Some("bingx"), json!("manual")).await;
        self.set("profit.transit_manual_s", Some("bingx"), json!(16)).await;
        let now = Utc::now();
        let mut vol = self.core.inner.vol.lock().unwrap();
        for i in 0..60 {
            let p = if i % 2 == 0 { d("0.0078") } else { d("0.0078234") };
            let t = now - chrono::Duration::seconds(600 - i * 10);
            vol.sample(&v(to), &asset(), &arb::core::types::Cash::Base, Side::Sell, &v("bingx"), p, t, Some(60));
        }
    }

    pub fn saved(&self, id: &str) -> Deal {
        self.core.deals().into_iter().find(|x| x.id == id).unwrap()
    }

    pub fn lines(&self, id: &str) -> Vec<String> {
        self.saved(id).timeline.into_iter().map(|x| x.1).collect()
    }

    /// Ордера на bingx: (рыночный ли, количество, цена заявки).
    pub fn orders(&self) -> Vec<(bool, Decimal, Decimal)> {
        let all = self.bingx.0.orders.lock().unwrap();
        all.iter().map(|(r, m)| (*m, r.qty, r.worst_price.get())).collect()
    }

    pub fn replies(&self, list: &[Reply]) {
        self.bingx.0.replies.lock().unwrap().extend(list);
    }
}
