//! Файл: replay/raw_eval.rs
//! Что делает: появление сигнала биржа ↔ биржа по ленте: на кадр стакана пары — пересчёт направлений монеты с этой
//! биржей (цены — raw_signal.rs), фильтр шума тем же core/signal.rs Signals::update (пороги — Params::read, как
//! evaluate.rs для направления без DEX), σ — тем же core/vol.rs Volatility::sample/measure (как evaluate.rs:162-174,
//! окно profit.sigma_window_min). Свежесть стакана — правила котировки бирж (venues/bingx/book.rs freeze):
//! соединение молчит дольше feed.stale_after_ms, кадра пары нет дольше venue.book_stale_ms — «устарело» (подтверждения
//! тихой пары по REST в журнале нет). Строка результата — только при смене состояния направления.
//! Кто вызывает: replay/raw_run.rs.
//! От чего зависит: core (signal, vol, types, registry), replay/raw_signal.rs, replay/raw_out.rs, settings.
//! Настройки: signal.min_hold_ms, signal.min_hold_updates, signal.anomaly_spread_pct, profit.sigma_window_min,
//! feed.stale_after_ms, venue.book_stale_ms.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::core::market_state::MarketState;
use crate::core::signal::{Params, Signals};
use crate::core::types::{Cash, Direction, Side, VenueId};
use crate::core::vol::Volatility;
use crate::settings::read::At;
use crate::settings::store::Store;

use super::raw_out::Out;
use super::raw_signal::{self, SideIn};

/// Направление и тикеры монеты на биржах A и B.
#[derive(Clone)]
pub struct Dir {
    pub id: String,
    pub dir: Direction,
    pub ta: String,
    pub tb: String,
}

/// Память сигнала прогона.
#[derive(Default)]
pub struct Eval {
    signals: Signals,
    vol: Volatility,
    last: HashMap<String, String>,
    /// Последнее сообщение соединения: (биржа, соединение) → t.
    pub conn_seen: HashMap<(String, String), i64>,
    /// Последний кадр пары: (биржа, тикер) → (соединение, t).
    pub pair_seen: HashMap<(String, String), (String, i64)>,
    /// Ставка тейкера биржи: Ok — все ответы одинаковы; Err — причина.
    pub fees: BTreeMap<String, Result<Decimal, String>>,
}

impl Eval {
    /// Что делает: учесть ставку из ответа REST. Принимает: биржу, ставку. Ошибок нет.
    pub fn fee(&mut self, venue: &str, r: Decimal) {
        let e = self.fees.entry(venue.to_string()).or_insert(Ok(r));
        if matches!(e, Ok(x) if *x != r) {
            *e = Err(format!(
                "нет входа: у {venue} ответы ставки тейкера разные, пара ответа в журнале не записана"
            ));
        }
    }

    /// Что делает: свежесть стакана стороны на момент t. Принимает: настройки, биржу, тикер, t. Ошибки: причина.
    fn fresh(&self, s: &Store, v: &VenueId, ticker: &str, t: i64) -> Result<(), String> {
        let at = At {
            venue: Some(&v.0),
            coin: None,
        };
        let stale = s
            .integer("feed.stale_after_ms", at)
            .map_err(|e| e.message)? as i64;
        let pair = s
            .integer("venue.book_stale_ms", at)
            .map_err(|e| e.message)? as i64;
        let (conn, ft) = self
            .pair_seen
            .get(&(v.0.clone(), ticker.to_string()))
            .ok_or_else(|| format!("{}: стакана {ticker} нет", v.0))?;
        let alive = self
            .conn_seen
            .get(&(v.0.clone(), conn.clone()))
            .copied()
            .unwrap_or(*ft);
        if t - alive > stale {
            return Err(format!("{}: соединение молчит {} мс", v.0, t - alive));
        }
        if t - ft > pair {
            return Err(format!("{}: кадра пары {ticker} нет {} мс", v.0, t - ft));
        }
        Ok(())
    }

    /// Что делает: пересчёт направления на момент t; строка результата при смене состояния. Принимает: настройки,
    /// рынок, направление, t, писатель. Ошибки: запись.
    pub fn eval(
        &mut self,
        s: &Store,
        m: &MarketState,
        d: &Dir,
        t: i64,
        out: &mut Out,
    ) -> Result<(), String> {
        let now: DateTime<Utc> = super::raw_venue::at(t);
        let fee = |v: &VenueId| {
            self.fees.get(&v.0).cloned().unwrap_or_else(|| {
                Err(format!(
                    "нет входа: ставки тейкера {} в журнале ещё нет",
                    v.0
                ))
            })
        };
        let a = SideIn {
            venue: &d.dir.buy_on,
            ticker: &d.ta,
            fee: fee(&d.dir.buy_on),
        };
        let b = SideIn {
            venue: &d.dir.sell_on,
            ticker: &d.tb,
            fee: fee(&d.dir.sell_on),
        };
        let prices = self
            .fresh(s, a.venue, a.ticker, t)
            .and_then(|_| self.fresh(s, b.venue, b.ticker, t))
            .and_then(|_| raw_signal::prices(s, m, &d.dir, &a, &b));
        let window = s.integer("profit.sigma_window_min", At::default()).ok();
        if let Ok(p) = &prices {
            self.vol.sample(
                a.venue,
                &d.dir.asset,
                &d.dir.buy_cash,
                Side::Buy,
                b.venue,
                p.buy,
                now,
                window,
            );
            self.vol.sample(
                b.venue,
                &d.dir.asset,
                &d.dir.sell_cash,
                Side::Sell,
                a.venue,
                p.sell,
                now,
                window,
            );
        }
        // Решение 510: причина «нет цены» — NoPriceReason; текст разбора записи — через From<String>.
        let prices = prices.map_err(crate::core::no_price::NoPriceReason::from);
        let view = self.signals.update(&d.dir, prices, &Params::read(s), now);
        let state = serde_json::to_value(&view.state).unwrap_or(Value::Null);
        let (kind, why) = match &state {
            Value::String(k) => (k.clone(), Value::Null),
            Value::Object(o) => o
                .iter()
                .next()
                .map(|(k, v)| (k.clone(), v.clone()))
                .unwrap_or_default(),
            _ => (String::new(), Value::Null),
        };
        if self.last.get(&d.id) == Some(&kind) {
            return Ok(());
        }
        self.last.insert(d.id.clone(), kind.clone());
        let sigma = |vol: &mut Volatility, v: &VenueId, cash: &Cash, side: Side, p: &VenueId| match window {
            Some(w) => vol
                .sigma(v, &d.dir.asset, cash, side, p, w, now)
                .map(|x| x.to_string())
                .unwrap_or_else(|e| e),
            None => "profit.sigma_window_min не задана".to_string(),
        };
        let (sa, sb) = if kind == "Candidate" {
            (
                sigma(&mut self.vol, a.venue, &d.dir.buy_cash, Side::Buy, b.venue),
                sigma(&mut self.vol, b.venue, &d.dir.sell_cash, Side::Sell, a.venue),
            )
        } else {
            (String::new(), String::new())
        };
        out.line(json!({
            "k": "signal", "t": t, "id": d.id, "ticker": d.dir.asset.ticker,
            "buy": d.dir.buy_on.0, "sell": d.dir.sell_on.0, "state": kind, "why": why,
            "spread_pct": view.spread_pct.map(|x| x.round_dp(6).to_string()),
            "fees_pct": view.prices.as_ref().map(|p| p.fees_pct.round_dp(6).to_string()),
            "sigma_buy": sa, "sigma_sell": sb,
        }))
    }
}
