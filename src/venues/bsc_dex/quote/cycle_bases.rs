//! Файл: venues/bsc_dex/quote/cycle_bases.rs
//! Что делает: решения 564, 565, 566 (Т4 — база «автоматически»; С4, С5, С6, С7; этап 5 DEX ↔ DEX, 4.3 проекта) — выбор
//! базы круга (поворота) и сигнал в одном режиме:
//! - поворот допустим: путь от базы к якорю есть (usd_path.rs); режим кошелька — база ∈ dex_dex.base_tokens и есть
//!   хотя бы у одного кошелька списка «DEX ↔ DEX» (суд С-8-1, cycle_held.rs; не прочитано — без этого условия); режим
//!   займа — у кредиторов dex_dex.lenders есть запас базы (книга flash_book.rs на блоке головы; кредитор, чей контракт
//!   вызывают шаги круга, исключён — flash_pick.rs busy, И4; не принятый записью — exec/flash/proven.rs, как у сделки). Налоги 0/0/0 всех токенов круга (и базы, С7) и
//!   coin.blocked (С6) проверяет вызывающий для всего круга;
//! - верх входа сигнала = money.max_per_trade_usd / курс базы (С4: одна цифра на любую базу), в займе — dex_dex.loan_max_usd
//!   (решение 667; не задана — то же) и ещё ≤ доступно у лучшего кредитора; курс базы — через пулы на сумме прибыли, но не больше входа (решение 690:
//!   продаётся прибыль, а не вход займа), газ в базу — курс натива / курс базы (С5); оба курса — середина по глубине первых пулов
//!   (bases_liquid.rs fair, решение 690; прежде база — наименьший выход, натив — наибольший). Решение 667: сумма курса не
//!   меньше 1 USD — у убыточного круга вход ≈ 0,008 USD, это единицы токена с 6–8 знаками, и курс терял до половины;
//! - сигнал — существующий cycle_scan.rs signal (ноги, строгий верх ρ, оптимальный вход, форма, газ); в займе — выбор
//!   кредитора на входе сигнала и комиссия (округлена вверх) вычтена из чистой прибыли (DexCycle.flash);
//! - из допустимых поворотов — с наибольшей чистой прибылью в USD-монете сети после комиссии займа;
//! - gate / blocked — налоги 0/0/0 каждого токена круга (С7) и coin.blocked (С6) — для всего круга (вызывающий).
//!
//! Решение 579, этап 3 (§3, §4; A1, A4, Б3, Б6): база режима кошелька — и токен кассы (place_cash.rs) с остатком ≥
//! dex_dex.size_step_usd; курс — bases_liquid.rs (нет пути к якорю — составная оценка: гейт глубины depth_gate.rs,
//! исполнение — только при обмене выручки, bases_convert.rs; остров — сигнал без исполнения на dex_dex.probe_input_base).
//!
//! Кто вызывает: quote/cycle_scan_uni.rs.
//! От чего зависит: quote/{cycle_scan (signal), usd_path, usd_anchor, flash_book, flash_pick, cycle, cycle_audit}.rs,
//! exec/flash/{mod (Lender), proven}.rs, num.rs, core/types (FlashInfo).
//! Настройки: money.max_per_trade_usd [пара DEX ↔ DEX, иначе площадка DEX], dex_dex.loan_max_usd, dex.native_wrapped; через вызываемые — dex_dex.lenders, dex.*.

use std::collections::HashMap;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::FlashInfo;

use super::super::exec::flash::{Lender, proven};
use super::super::num;
use super::super::pools::graph::Graph;
use super::cycle::{self, CycleSignal};
use super::cycle_audit::Audit;
use super::cycle_rate::Rates;
use super::cycle_tally::Lost;
use super::bases_liquid::{Fair, Liquid, Via};
use super::cycle_wait::Kind;
use super::route_paths::RoutePath;
use super::usd_anchor::Anchor;
use super::usd_path::Ladder;
use super::{Quoting, cycle_scan, flash_pick};

// Решение 579, этап 3: gate и blocked вынесены дословно в cycle_bases_gate.rs (файл не больше 200 строк).
pub use super::cycle_bases_gate::{blocked, gate, top_usd};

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
    /// Решение 720: курс натива проверен.
    pub sure: bool,
    pub bases: &'a [Address],
    /// Суд С-8-1 (Б1): базы, которые есть у кошельков «DEX ↔ DEX» (cycle_held.rs); None — не прочитаны (не ограничивать).
    pub held: Option<&'a std::collections::HashSet<Address>>,
    pub lenders: &'a [Lender],
    pub block: u64,
    /// Решение 579, этап 3: лестницы ликвидных монет (составная оценка) и токены кассы с наибольшим остатком.
    pub liquid: &'a Liquid,
    pub cash: &'a HashMap<Address, U256>,
    /// Решение 720: курсы баз и натива этого прохода для сделки (publish).
    pub told: std::sync::Mutex<HashMap<Address, (Decimal, Decimal)>>,
}

/// Сигнал круга в режиме: сигнал, займ, чистая прибыль в USD-монете сети (None — газ не переведён).
pub struct Pick {
    pub sig: CycleSignal,
    pub flash: Option<FlashInfo>,
    pub usd: Option<Decimal>,
    /// Решение 720: цена монеты и натива проверены.
    pub sure: bool,
}

impl Pick {
    /// Исполним и с прибылью. Ошибок нет.
    fn good(&self) -> bool {
        self.sig.executable && self.usd.is_some_and(|u| u > Decimal::ZERO)
    }

    fn rank(&self) -> (bool, bool, Decimal) {
        (self.good(), self.sure, self.usd.unwrap_or(Decimal::MIN))
    }
}

impl Pass<'_> {
    /// Что делает: курс токена в USD-монете сети на сумме `amount` (за 1 токен). Принимает: токен, decimals, сумму. Решение
    /// 690: один и тот же курс у базы и натива — середина по глубине первых пулов (bases_liquid.rs fair).
    /// Возвращает: курс; None — остров или пути нет. Ошибок нет.
    pub fn price(&self, t: Address, dec: u8, amount: Decimal) -> Option<Decimal> {
        self.priced(t, dec, amount).map(|x| x.0)
    }

    /// Курс, как price, и верят ли ему: проверен весь путь монеты и курс натива (решения 698, 720). Ошибок нет.
    pub fn priced(&self, t: Address, dec: u8, amount: Decimal) -> Option<Fair> {
        let env = (self.g, self.rates, self.ladder);
        let x = self.liquid.fair(&self.q.ctx, env, self.anchor.dec, (t, dec, amount))?;
        Some((x.0, x.1 && self.sure))
    }

    /// Конец прохода: его курсы — сделке одной пачкой. Срок курса (feed.stale_after_ms) идёт отсюда, а не с середины прохода: на Base
    /// предел 3,5 с, и у первых кругов прохода он кончался раньше сделки. Ошибок нет.
    pub fn publish(&self) {
        for (t, (usd, nat)) in self.told.lock().unwrap_or_else(|p| p.into_inner()).drain() {
            super::usd_path::remember(self.q.ctx.place.id, t, usd, nat);
        }
    }

    /// Курсы базы и натива прохода — сделке (publish); под сомнением не отдаются (решение 697). Ошибок нет.
    pub fn tell(&self, base: Address, (usd, sure): Fair) {
        if let Some(nat) = self.native.filter(|_| sure) {
            self.told.lock().unwrap_or_else(|p| p.into_inner()).insert(base, (usd, nat));
        }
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
        let (mut best, mut wait, mut lost): (Option<Pick>, Option<Kind>, Option<Lost>) = (None, None, None);
        let mut unsure: Vec<Address> = Vec::new();
        let turns = super::cycle_turns::of(path); // решение 695: Nami и Supernova — последним шагом
        for (k, &s) in turns.order.iter().enumerate() {
            if k == turns.first && best.as_ref().is_some_and(Pick::good) {
                break;
            }
            let rot = RoutePath { steps: path.steps[s..].iter().chain(&path.steps[..s]).cloned().collect() };
            let base = rot.steps[0].token_in;
            // Режим кошелька (проект 4.3, суд С-8-1; 579 этап 3 — A1): база ∈ dex_dex.base_tokens или токен кассы, И есть
            // хотя бы у одного кошелька.
            let listed = self.bases.contains(&base);
            if !flash && !self.owned(base) {
                continue;
            }
            let Some(&d) = dec.get(&base) else { continue };
            let via = self.liquid.via(ctx, self.g, self.ladder, base);
            let Some(p1) = self.price(base, d, Decimal::ONE) else {
                wait.get_or_insert(Kind::Anchor(base));
                if !flash && via == Via::Island && best.is_none() {
                    best = self.island(&rot, dec, base);
                }
                continue;
            };
            if !flash && !listed && !self.enough(base, d, p1) {
                continue;
            }
            let gated = via != Via::Direct || super::depth_gate::stage3(ctx.place.id, &rot);
            if gated && let Err(why) = super::depth_gate::deep(self.g, self.rates, &rot) {
                lost = Some(Lost::Build(why));
                continue;
            }
            let Some(mut cap) = top_usd(ctx, self.cap_usd, flash).checked_div(p1) else { continue };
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
            let to_base = self.native.and_then(|nat| nat.checked_div(p1));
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
            // Решение 690: продаётся прибыль, а не вход займа, — курс на меньшей из двух сумм; 667: не меньше чем на 1 USD.
            // Решение 720: сумма курса — до одной значащей цифры: у кругов одной базы она общая, и память курсов прохода работает.
            let sum = sig.gross_profit.min(sig.input).max(Decimal::ONE.checked_div(p1).unwrap_or(Decimal::ONE));
            let (pin, sure) = self.priced(base, d, sum.round_sf(1).unwrap_or(sum)).unwrap_or((p1, false));
            let same = ctx.addr("dex.native_wrapped").is_ok_and(|w| w == base);
            let rate = if same { self.native.map(|_| Decimal::ONE) } else { self.native.and_then(|nat| nat.checked_div(pin)) };
            sig.bnb_cost_in_base = rate.map(|r| sig.bnb_cost * r);
            sig.net_profit = sig.bnb_cost_in_base.map(|c| sig.gross_profit - c);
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
            if via != Via::Direct && sig.executable {
                let qty = sig.net_profit.unwrap_or(sig.gross_profit);
                if let Some(why) = super::bases_convert::blocked(self, base, &ticker, qty).await {
                    (sig.executable, sig.exec_note) = (false, Some(why));
                }
            }
            if !sure {
                unsure.push(base);
            }
            if sig.executable && !sure {
                (sig.executable, sig.exec_note) = (false, Some(super::side_trust::DOUBT.into()));
            }
            self.tell(base, (pin, sure));
            let usd = sig.net_profit.map(|v| v * pin);
            if sig.gross_profit > Decimal::ZERO && sure && usd.is_some_and(|u| u <= Decimal::ZERO) {
                wait.get_or_insert(Kind::Gas(self.gas));
            }
            // Решения 697, 720: сначала — поворот, который можно исполнить с прибылью, затем — с проверенной ценой, затем — прибыльнее.
            let new = Pick { sig, flash: info, usd, sure };
            if best.as_ref().is_none_or(|x| new.rank() > x.rank()) {
                best = Some(new);
            }
        }
        // Прибыльного исполнимого поворота нет — проверяются пулы всех монет, чья цена под сомнением.
        if !best.as_ref().is_some_and(Pick::good) {
            unsure.into_iter().for_each(|t| self.liquid.needs(t));
        }
        let positive = best.as_ref().is_some_and(|b| b.usd.is_some_and(|u| u > Decimal::ZERO));
        (best, if positive { None } else { wait }, lost)
    }
}
