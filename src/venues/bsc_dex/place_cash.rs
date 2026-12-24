//! Файл: venues/bsc_dex/place_cash.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §3, Б4, Р3-Н1, Р3-Н2, Р4-Н7; таблица Б4) — касса DEX ↔ DEX: остатки
//! токенов вселенной на кошельках списка «DEX ↔ DEX» площадки (экран «Маппинг кошельков», решение 573):
//! - задача службы вселенной (venue_universe.rs universe_start — значит при dex_dex.enabled в любом режиме, вне
//!   Subs.change): на каждой новой голове (Parts.heads или голова вселенной) — balanceOf пачками Multicall3 окружением
//!   служб (своя очередь) только по парам (кошелёк, токен вселенной), ещё не прочитанным (множество прочитанных пар, не
//!   индекс — Р3-Н1), и по токенам, у которых был Transfer на кошелёк или с него (wallet/events.rs → seen); откат
//!   balanceOf: ещё не читанная пара (не ERC-20, спам) — прочитана, остатка нет; у читанной остаток прежний; Transfer
//!   ждёт дальше у обеих — откатить мог сосед по пачке, съевший газ (решение 637). Хранит все ненулевые остатки;
//! - в режиме Площадки (П, не во время передачи) ненулевые токены кассы дописываются в Parts.tokens — Tokens П = касса
//!   (design §2): balances() в П показывает их (Р3-Н2). Запись — под Subs.change (place_cash_tokens.rs, суд В2), вне П
//!   Parts.tokens не трогается (список рынка);
//! - held — ненулевые токены кассы с наибольшим остатком среди кошельков: кандидаты в базы режима кошелька
//!   (quote/cycle_bases.rs) и базы отбора (quote/bases_liquid.rs selection); «есть у кошелька» на блоке прохода
//!   проверяет quote/cycle_held.rs свежей пачкой.
//!
//! dex_dex.enabled = нет — касса не читает (Р4-Н7: balances() в П — только газ). Сбой пачки не держит остальные; её
//! пары, и с Transfer, — снова на следующей голове (решение 637, place_cash_seen.rs).
//! Кто вызывает: venue_universe.rs (run), venue_cycle_balance.rs (note), wallet/events.rs (seen),
//! quote/{cycle_scan_uni, cycle_held, bases_liquid}.rs (held), parts_universe.rs (поле Universe.cash).
//! От чего зависит: place_cash_seen.rs, parts.rs, parts_universe.rs, pools/universe_enum.rs (aggregate), node/abi.rs
//! (IERC20), wallet/signer.rs, settings/accounts.
//! Настройки: dex_dex.enabled, dex.multicall3, dex_dex.universe_batch; список кошельков строки «DEX ↔ DEX» площадки.
//!
//! ERC-20 balanceOf — https://eips.ethereum.org/EIPS/eip-20 ; Multicall3 aggregate3 — https://github.com/mds1/multicall3 .

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use crate::core::types::Asset;
use crate::gateway::errors::GatewayResult;
use crate::settings::accounts::ROW_DEX_DEX;
use crate::storage::journal::Level;

use super::node::abi::IERC20;
use super::parts::Parts;
use super::parts_universe::Universe;
use super::pools::universe_enum::{Answer, aggregate};
use super::wallet::signer;

#[path = "place_cash_seen.rs"]
mod waiting;
pub use waiting::seen;

/// Пара (кошелёк, токен).
type Pair = (Address, Address);

/// Память кассы: прочитанные пары и ненулевые остатки. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Cash(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    read: HashSet<Pair>,
    have: HashMap<Pair, U256>,
}

/// Кассы площадок: одна на площадку (вселенная создаётся один раз — parts_universe.rs; проход циклов берёт по площадке).
static ALL: LazyLock<Mutex<HashMap<&'static str, Cash>>> = LazyLock::new(Default::default);

/// Что делает: касса площадки (создаётся при первом вызове). Ошибок нет.
pub fn of(venue: &'static str) -> Cash {
    ALL.lock().unwrap_or_else(|p| p.into_inner()).entry(venue).or_default().clone()
}

/// Что делает: остаток пары прочитан другим путём (cycle_balance). Ошибок нет.
pub fn note(c: &Cash, wallet: Address, token: Address, units: U256) {
    c.0.lock().unwrap_or_else(|p| p.into_inner()).set((wallet, token), units);
}

impl Inner {
    fn set(&mut self, k: Pair, units: U256) {
        self.read.insert(k);
        if units.is_zero() {
            self.have.remove(&k);
        } else {
            self.have.insert(k, units);
        }
    }
}

impl Cash {
    /// Что делает: записать ответы пачки `part` (откат — см. шапку). Возвращает: откатившиеся пары — их перевод, если
    /// он был, ещё не прочитан. Ошибок нет.
    fn take(&self, part: &[Pair], got: Vec<Answer>) -> Vec<Pair> {
        let mut m = self.0.lock().unwrap_or_else(|x| x.into_inner());
        let mut silent = Vec::new();
        for (k, a) in part.iter().zip(got) {
            m.read.insert(*k); // откат: у не читанной остатка и не было, у читанной — прежний
            match a.ok().and_then(|x| IERC20::balanceOfCall::abi_decode_returns(&x).ok()) {
                Some(units) => m.set(*k, units),
                None => silent.push(*k),
            }
        }
        silent
    }

    /// Что делает: ненулевые токены кассы — наибольший остаток среди кошельков. Ошибок нет.
    pub fn held(&self) -> HashMap<Address, U256> {
        let m = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let mut out: HashMap<Address, U256> = HashMap::new();
        for ((_, t), u) in &m.have {
            let slot = out.entry(*t).or_default();
            *slot = (*slot).max(*u);
        }
        out
    }

    /// Что делает: пары к чтению — непрочитанные и с переводами. Ошибок нет.
    pub fn due(&self, owners: &[Address], tokens: &[Address], dirty: &HashSet<(Address, Address)>) -> Vec<(Address, Address)> {
        let m = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let mut out: Vec<Pair> = owners.iter().flat_map(|o| tokens.iter().map(move |t| (*o, *t))).filter(|k| !m.read.contains(k)).collect();
        out.extend(dirty.iter().filter(|k| owners.contains(&k.0)));
        out.sort();
        out.dedup();
        out
    }
}

/// Что делает: задача кассы (см. шапку) — работает до отмены процесса. Принимает: состояние адаптера, вселенную.
/// Ошибок нет (сбой — запись журнала dex.universe один раз на текст).
pub async fn run(p: Parts, u: Universe, subs: super::resubscribe::Subs) {
    let (mut a, mut b) = (p.heads.watch(), u.heads.watch());
    let mut told = String::new();
    loop {
        tokio::select! {
            r = a.changed() => if r.is_err() { return },
            r = b.changed() => if r.is_err() { return },
        }
        let why = match step(&p, &u, &subs).await {
            Ok(()) => String::new(),
            Err(e) => e.message,
        };
        if why != told && !why.is_empty() {
            let msg = format!("касса DEX ↔ DEX: остатки кошельков не прочитаны: {why}");
            p.ctx.log(Level::Warn, super::pools::universe::KIND, msg, None).await;
        }
        told = why;
    }
}

/// Что делает: один шаг кассы — все пачки. Ошибки: NotConfigured (dex.multicall3, universe_batch), первая ошибка пачки.
async fn step(p: &Parts, u: &Universe, subs: &super::resubscribe::Subs) -> GatewayResult<()> {
    let ctx = p.service_ctx();
    if !ctx.flag("dex_dex.enabled").unwrap_or(false) {
        return Ok(());
    }
    let acc = ctx.settings.accounts();
    let mut owners = Vec::new();
    for id in acc.list_at(ROW_DEX_DEX, ctx.place.id) {
        let mut c = ctx.clone();
        c.account = Some(id);
        owners.extend(signer::address(&c).ok());
    }
    let tokens: Vec<Address> = u.tokens.all().into_iter().map(|t| t.address).collect();
    let due = u.cash.due(&owners, &tokens, &waiting::list(ctx.place.id));
    let mut bad = None;
    if !due.is_empty() {
        let mc = ctx.addr("dex.multicall3")?;
        let batch = usize::try_from(ctx.int("dex_dex.universe_batch")?).unwrap_or(1).max(1);
        for part in due.chunks(batch) {
            let calls: Vec<(Address, Bytes)> =
                part.iter().map(|(o, t)| (*t, Bytes::from(IERC20::balanceOfCall { owner: *o }.abi_encode()))).collect();
            let taken = waiting::Taken::new(ctx.place.id, part);
            match aggregate(&ctx, mc, &calls).await {
                Ok(got) => taken.read(&u.cash.take(part, got)),
                Err(e) => bad = bad.or(Some(e)),
            }
        }
    }
    // П3-М2: замок Subs.change — только если есть что дописать (проверка без замка, запись — под ним заново).
    if p.place.is_p() && missing(p, u) {
        subs.place_cash_tokens(p, u).await;
    }
    bad.map_or(Ok(()), Err)
}

/// Что делает: есть ли ненулевые токены кассы, которых нет в Parts.tokens (без замка). Ошибок нет.
fn missing(p: &Parts, u: &Universe) -> bool {
    let known: HashSet<Address> = p.tokens.all().into_iter().map(|t| t.address).collect();
    u.cash.held().into_keys().any(|t| !known.contains(&t))
}

/// Что делает: Tokens П = касса (см. шапку) — ненулевые токены кассы, которых нет в Parts.tokens, дописываются (тикер —
/// из Tokens вселенной, иначе адрес). Звать только под Subs.change (place_cash_tokens.rs). Ошибок нет.
pub fn place_tokens(p: &Parts, u: &Universe) {
    let list = p.tokens.all();
    let known: HashSet<Address> = list.iter().map(|t| t.address).collect();
    let add: Vec<Address> = u.cash.held().into_keys().filter(|t| !known.contains(t)).collect();
    if add.is_empty() {
        return;
    }
    let asset = |ticker: String, a: Address| Asset { chain: None, ticker, contract: Some(a) };
    let mut all: Vec<Asset> = list.into_iter().map(|t| asset(t.ticker, t.address)).collect();
    all.extend(add.into_iter().map(|a| asset(u.tokens.ticker_of(a).unwrap_or_else(|| format!("{a:#x}")), a)));
    p.tokens.set(&all);
}
