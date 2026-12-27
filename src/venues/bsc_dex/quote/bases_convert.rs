//! Файл: venues/bsc_dex/quote/bases_convert.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §4, Р3-Н5, Р3-Н6; таблица Б3, A4) — исполнимость круга с СОСТАВНОЙ
//! оценкой базы (база без пути к якорю в пределах dex.route_max_hops, bases_liquid.rs Via::Liquid): круг исполняется,
//! только если выручку можно сразу обменять в валюту dex_dex.proceeds_token (О-2 Тиграна: выручка не лежит в
//! экзотической монете):
//! - dex_dex.proceeds_token задана;
//! - котировка обмена «база → валюта» отвечает — та же, что у Venue::dex_convert_quote (venue_convert.rs: котировка
//!   вселенной с Ctx.convert = да и токенами с якорем-валютой; умный режим через промежуточные или граф — Р3-Н6);
//! - газ обмена проходит dex_dex.convert_gas_max_pct, как у ядра (core/proceeds_quote.rs payback): выход − газ > 0 и
//!   газ ≤ выход × доля / 100; газ и выход — в USD-монете сети по курсам прохода (газ — курс натива, выход — курс валюты).
//!
//! Иначе — причина: круг остаётся сигналом с этой причиной (CycleSignal.executable = нет). Остров — своя причина
//! (cycle_bases.rs). Итог — один раз за проход на (база, ступень суммы — одна значащая цифра; суд М1) (Liquid.memo).
//! Здесь же (impl Pass) — owned (база режима кошелька), A1 «остаток кассы ≥ dex_dex.size_step_usd» и сигнал острова на dex_dex.probe_input_base.
//! Кто вызывает: quote/cycle_bases.rs, quote/cycle_scan_uni.rs (told).
//! От чего зависит: quote/{bases_liquid, cycle_bases, mod}.rs, tokens_convert.rs, gas_ticker.rs.
//! Настройки: dex_dex.proceeds_token, dex_dex.convert_gas_max_pct [площадка DEX]; через котировку — dex.*.

use alloy_primitives::Address;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::core::types::{Asset, Side};

use super::super::gas_ticker;
use super::bases_liquid::{Liquid, proceeds_token};
use std::collections::HashMap;
use std::time::Instant;

use super::super::num;
use super::cycle_bases::{Pass, Pick};
use super::route_paths::RoutePath;
use super::cycle_scan;

/// Текст причины острова (нет пути ни к одной ликвидной монете).
pub const ISLAND: &str = "остров: выручку не обменять — у базы нет пути ни к одной ликвидной монете сети";

/// Что делает: причина «не исполняется» для составной базы (см. шапку); из памяти прохода, если уже считалась.
/// Принимает: проход, базу, тикер базы, сумму выручки (база). Возвращает: None — исполним; Some(причина). Ошибок нет.
pub async fn blocked(p: &Pass<'_>, base: Address, ticker: &str, qty: Decimal) -> Option<String> {
    let key = (base, qty.round_sf(1));
    if let Some(x) = p.liquid.memo.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return x.clone();
    }
    let at = Instant::now();
    let why = check(p, base, ticker, qty).await.err();
    {
        let mut spent = p.liquid.spent.lock().unwrap_or_else(|e| e.into_inner());
        *spent = (spent.0 + 1, spent.1 + at.elapsed());
    }
    p.liquid.memo.lock().unwrap_or_else(|e| e.into_inner()).insert(key, why.clone());
    why
}

/// Что делает: число и время проверок обмена выручки (при счёте в потоках — сумма по потокам) — в строку итога прохода
/// (cycle_tally.rs) и её данные. Проверок не было — строка прежняя. Принимает: память прохода, строку. Ошибок нет.
pub fn told(l: &Liquid, (text, data): &mut (String, Value)) {
    let (n, t) = *l.spent.lock().unwrap_or_else(|e| e.into_inner());
    if n == 0 {
        return;
    }
    let ms = t.as_millis() as u64;
    text.push_str(&format!(" Обмен выручки составных баз: проверок {n} за {ms} мс."));
    if let Some(d) = data.as_object_mut() {
        d.insert("convert".into(), json!({ "checks": n, "ms": ms }));
    }
}

/// Что делает: проверка (см. шапку). Ошибки: причина текстом.
async fn check(p: &Pass<'_>, base: Address, ticker: &str, qty: Decimal) -> Result<(), String> {
    let ctx = &p.q.ctx;
    let tag = "составная база (нет пути к якорю в пределах dex.route_max_hops)";
    let cur = proceeds_token(ctx).ok_or_else(|| format!("{tag}: не задана dex_dex.proceeds_token — выручку не обменять"))?;
    let pct = ctx.dec("dex_dex.convert_gas_max_pct").map_err(|e| format!("{tag}: {}", e.message))?;
    if qty <= Decimal::ZERO {
        return Err(format!("{tag}: выручки нет"));
    }
    let mut q = p.q.clone();
    q.ctx.convert = true;
    q.tokens = q.tokens.anchored(cur);
    let asset = Asset { chain: None, ticker: ticker.to_string(), contract: Some(base) };
    let quote = q.quote(&asset, Side::Sell, qty).await.map_err(|e| format!("{tag}: котировка обмена выручки — {}", e.message))?;
    let out = quote.fillable_qty.min(qty) * quote.avg_price;
    let gas_t = gas_ticker::label(ctx);
    let gas: Decimal = quote.costs.iter().filter(|c| !c.in_price && c.asset == gas_t).map(|c| c.amount).sum();
    let dec = q.tokens.decimals(ctx, cur).await.map_err(|e| format!("{tag}: decimals валюты — {}", e.message))?;
    let price = p.price(cur, dec, out.max(Decimal::ONE)).ok_or_else(|| format!("{tag}: нет курса валюты выручки"))?;
    let native = p.native.ok_or_else(|| format!("{tag}: нет курса монеты газа"))?;
    let (out_usd, gas_usd) = (out * price, gas * native);
    if out_usd - gas_usd > Decimal::ZERO && gas_usd * Decimal::ONE_HUNDRED <= out_usd * pct {
        Ok(())
    } else {
        Err(format!("{tag}: газ обмена выручки ≈ {} USD при выходе ≈ {} USD — не проходит dex_dex.convert_gas_max_pct", gas_usd.round_dp(4), out_usd.round_dp(4)))
    }
}

impl Pass<'_> {
    /// Что делает: может ли токен быть базой режима кошелька: dex_dex.base_tokens или токен кассы, и есть у кошелька «DEX ↔
    /// DEX» (cycle_held.rs; не прочитано — без этого условия). Ошибок нет.
    pub(super) fn owned(&self, t: Address) -> bool {
        (self.bases.contains(&t) || self.cash.contains_key(&t)) && self.held.is_none_or(|h| h.contains(&t))
    }

    /// Что делает: A1 — остаток токена кассы ≥ dex_dex.size_step_usd по курсу базы (не задана — нет). Ошибок нет.
    pub(super) fn enough(&self, t: Address, dec: u8, p1: Decimal) -> bool {
        let have = self.cash.get(&t).and_then(|u| num::to_decimal(*u, dec)).unwrap_or_default();
        self.q.ctx.dec("dex_dex.size_step_usd").is_ok_and(|step| have * p1 >= step)
    }

    /// Что делает: остров — сигнал на dex_dex.probe_input_base без исполнения (bases_convert.rs ISLAND). Ошибок нет.
    pub(super) fn island(&self, rot: &RoutePath, dec: &HashMap<Address, u8>, base: Address) -> Option<Pick> {
        let cap = self.q.ctx.dec("dex_dex.probe_input_base").ok()?;
        let ticker = self.q.tokens.ticker_of(base).unwrap_or_else(|| format!("{base:#x}"));
        let b = (base, ticker.as_str(), None, None);
        let mut sig = cycle_scan::signal(self.q, self.audit, b, rot, dec, self.anchor.dec, cap, self.gas, self.tip).ok()?;
        sig.executable = false;
        sig.exec_note = Some(super::bases_convert::ISLAND.into());
        Some(Pick { sig, flash: None, usd: None, sure: false })
    }
}
