//! Файл: venues/bsc_dex/quote/cycle_bases.rs
//! Что делает: решения 564, 565, 566 (Т4 — база «автоматически»; С4, С5, С6, С7; этап 5 DEX ↔ DEX, 4.3 проекта) — выбор
//! базы круга (поворота) и сигнал в одном режиме:
//! - поворот допустим: путь от базы к якорю есть (usd_path.rs); режим кошелька — база ∈ dex_dex.base_tokens и есть
//!   хотя бы у одного кошелька списка «DEX ↔ DEX» (суд С-8-1, cycle_held.rs; не прочитано — без этого условия); режим
//!   займа — у кредиторов dex_dex.lenders есть запас базы (книга flash_book.rs на блоке головы; кредитор, чей контракт
//!   вызывают шаги круга, исключён — flash_pick.rs busy, И4; не принятый записью — exec/flash/proven.rs, как у сделки). Налоги 0/0/0 всех токенов круга (и базы, С7) и
//!   coin.blocked (С6) проверяет вызывающий для всего круга;
//! - верх входа сигнала = money.max_per_trade_usd / курс базы (С4: одна цифра на любую базу), в займе ещё ≤ доступно у
//!   лучшего кредитора; курс базы — через пулы на этой сумме (наименьший среди первых пулов), газ в базу — курс натива
//!   (наибольший) / курс базы (С5);
//! - сигнал — существующий cycle_scan.rs signal (ноги, строгий верх ρ, оптимальный вход, форма, газ); в займе — выбор
//!   кредитора на входе сигнала и комиссия (округлена вверх) вычтена из чистой прибыли (DexCycle.flash);
//! - из допустимых поворотов — с наибольшей чистой прибылью в USD-монете сети после комиссии займа;
//! - gate / blocked — налоги 0/0/0 каждого токена круга (С7) и coin.blocked (С6) — для всего круга (вызывающий).
//!
//! Кто вызывает: quote/cycle_scan_uni.rs.
//! От чего зависит: quote/{cycle_scan (signal), usd_path, usd_anchor, flash_book, flash_pick, cycle, cycle_audit}.rs,
//! exec/flash/{mod (Lender), proven}.rs, num.rs, core/types (FlashInfo).
//! Настройки: money.max_per_trade_usd [площадка DEX], dex.native_wrapped; через вызываемые — dex_dex.lenders, dex.*.

use std::collections::HashMap;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{CheckState, FlashInfo};
use crate::settings::scope::Scope;

use super::super::ctx::Ctx;
use super::super::exec::flash::{Lender, proven};
use super::super::num;
use super::super::pools::graph::Graph;
use super::cycle::{self, CycleSignal};
use super::cycle_audit::Audit;
use super::cycle_rate::Rates;
use super::cycle_tally::Lost;
use super::cycle_wait::Kind;
use super::route_paths::RoutePath;
use super::usd_anchor::Anchor;
use super::usd_path::Ladder;
use super::{Quoting, cycle_scan, flash_pick};

/// Окружение прохода для выбора базы.
pub struct Pass<'a> {
    pub q: &'a Quoting,
    pub g: &'a Graph,
    pub rates: &'a Rates,
    pub ladder: &'a Ladder,
    pub anchor: Anchor,
    pub audit: &'a Audit,
    pub gas: U256,
    pub tip: Decimal,
    pub cap_usd: Decimal,
    pub native: Option<Decimal>,
    pub bases: &'a [Address],
    /// Суд С-8-1 (Б1): базы, которые есть у кошельков «DEX ↔ DEX» (cycle_held.rs); None — не прочитаны (не ограничивать).
    pub held: Option<&'a std::collections::HashSet<Address>>,
    pub lenders: &'a [Lender],
    pub block: u64,
}

/// Сигнал круга в режиме: сигнал, займ, чистая прибыль в USD-монете сети (None — газ не переведён).
pub struct Pick {
    pub sig: CycleSignal,
    pub flash: Option<FlashInfo>,
    pub usd: Option<Decimal>,
}

impl Pass<'_> {
    /// Что делает: курс токена в USD-монете сети на сумме `amount` (за 1 токен). Принимает: токен, decimals, сумму,
    /// worst (наименьший среди первых пулов). Возвращает: курс; None — пути нет. Ошибок нет.
    pub fn price(&self, t: Address, dec: u8, amount: Decimal, worst: bool) -> Option<Decimal> {
        let units = num::to_units(amount, dec).filter(|u| !u.is_zero())?;
        let out = self.ladder.to_anchor(&self.q.ctx, self.g, self.rates, (t, units), worst)?;
        num::to_decimal(out, self.anchor.dec)?.checked_div(amount)
    }

    /// Что делает: лучший поворот круга `path` в режиме `flash` (см. шапку). Принимает: путь, decimals токенов.
    /// Возвращает: (сигнал, ожидание, почему последний поворот не стал сигналом — для итога прохода): сигнала нет —
    /// причина ожидания или None (отказ по цене / форме). Ошибок нет.
    pub async fn choose(
        &self,
        path: &RoutePath,
        dec: &HashMap<Address, u8>,
        flash: bool,
    ) -> (Option<Pick>, Option<Kind>, Option<Lost>) {
        let ctx = &self.q.ctx;
        let n = path.steps.len();
        let (mut best, mut wait, mut lost): (Option<Pick>, Option<Kind>, Option<Lost>) = (None, None, None);
        for s in 0..n {
            let rot = RoutePath { steps: path.steps[s..].iter().chain(&path.steps[..s]).cloned().collect() };
            let base = rot.steps[0].token_in;
            // Режим кошелька (проект 4.3, суд С-8-1): база ∈ dex_dex.base_tokens И есть хотя бы у одного кошелька.
            if !flash && (!self.bases.contains(&base) || self.held.is_some_and(|h| !h.contains(&base))) {
                continue;
            }
            let Some(&d) = dec.get(&base) else { continue };
            let Some(p1) = self.price(base, d, Decimal::ONE, true) else {
                wait.get_or_insert(Kind::Anchor(base));
                continue;
            };
            let mut cap = self.cap_usd / p1;
            let book = if flash {
                let rows = proven::book(ctx, self.lenders, base, self.block, false).await.unwrap_or_default();
                let busy = cycle::legs_for_cycle(self.q, &rot, self.anchor.dec, dec)
                    .map(|l| flash_pick::busy(ctx, &l))
                    .unwrap_or_default();
                let avail = rows.iter().filter(|(l, _)| !busy.contains(&l.address)).filter_map(|(_, o)| o.as_ref().ok());
                let Some(max) = avail.map(|o| o.available).max().and_then(|a| num::to_decimal(a, d)) else {
                    wait.get_or_insert(Kind::Lender(base));
                    let no = proven::refused(&rows);
                    if !no.is_empty() {
                        lost = Some(Lost::Build(format!("займ: {} ({})", proven::WHY, no.join(", "))));
                    }
                    continue;
                };
                cap = cap.min(max);
                Some((rows, busy))
            } else {
                None
            };
            let pc = self.price(base, d, cap, true).unwrap_or(p1);
            let to_base = self.native.and_then(|nat| nat.checked_div(pc));
            let ticker = self.q.tokens.ticker_of(base).unwrap_or_else(|| format!("{base:#x}"));
            let b = (base, ticker.as_str(), to_base, None);
            let audit = self.audit;
            let mut sig = match cycle_scan::signal(self.q, audit, b, &rot, dec, self.anchor.dec, cap, self.gas, self.tip) {
                Ok(x) => x,
                Err(l) => {
                    lost = Some(l);
                    continue;
                }
            };
            let mut info = None;
            if let Some((rows, busy)) = &book {
                let Some(amount) = num::to_units(sig.input, d) else { continue };
                let Ok(p) = flash_pick::pick(rows, amount, busy, &[]) else {
                    wait.get_or_insert(Kind::Lender(base));
                    continue;
                };
                let fee = num::to_decimal(p.fee, d).unwrap_or(Decimal::MAX);
                sig.net_profit = sig.net_profit.map(|v| v - fee);
                info = Some(FlashInfo { lender: p.lender.label(), fee_base: fee });
            }
            let pin = self.price(base, d, sig.input, true).unwrap_or(pc);
            if let Some(nat) = self.native {
                super::usd_path::remember(ctx.place.id, base, pin, nat);
            }
            let usd = sig.net_profit.map(|v| v * pin);
            if sig.gross_profit > Decimal::ZERO && usd.is_some_and(|u| u <= Decimal::ZERO) {
                wait.get_or_insert(Kind::Gas(self.gas));
            }
            if best.as_ref().is_none_or(|x| usd.unwrap_or(Decimal::MIN) > x.usd.unwrap_or(Decimal::MIN)) {
                best = Some(Pick { sig, flash: info, usd });
            }
        }
        let positive = best.as_ref().is_some_and(|b| b.usd.is_some_and(|u| u > Decimal::ZERO));
        (best, if positive { None } else { wait }, lost)
    }
}

/// Налоги 0/0/0 и coin.blocked каждого токена круга (С6, С7). Ошибки: Err(None) — налог не 0 (круг уходит);
/// Err(Some(ожидание)) — не проверен / заблокирован.
pub fn gate(ctx: &Ctx, q: &Quoting, path: &RoutePath) -> Result<(), Option<Kind>> {
    let mut tokens: Vec<Address> = path.steps.iter().map(|s| s.token_in).collect();
    tokens.sort();
    for t in tokens {
        if blocked(ctx, t) {
            return Err(Some(Kind::Blocked(t)));
        }
        match q.checks.coin(&t).map(|c| c.taxes) {
            Some(CheckState::Known(x)) if x.buy_pct.is_zero() && x.sell_pct.is_zero() && x.transfer_pct.is_zero() => {}
            Some(CheckState::Known(_)) => return Err(None),
            _ => return Err(Some(Kind::Tax(t))),
        }
    }
    Ok(())
}

/// Токен в ручном чёрном списке coin.blocked (решение 211 — область по адресу; у сети dex.chain — и «адрес@сеть»).
/// Ошибок нет.
pub fn blocked(ctx: &Ctx, t: Address) -> bool {
    let mut ids = vec![format!("{t:#x}")];
    if let Ok(net) = ctx.text("dex.chain") {
        ids.push(format!("{t:#x}@{net}"));
    }
    ids.into_iter().any(|id| ctx.settings.get_exact("coin.blocked", &Scope::Coin(id)).and_then(|v| v.as_bool()) == Some(true))
}
