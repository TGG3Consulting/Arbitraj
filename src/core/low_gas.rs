//! Файл: core/low_gas.rs
//! Что делает: решение 641 — уведомление «мало монеты газа» (risk.low_bnb) один раз на нехватку: по кошельку на площадке DEX, когда
//! газа стало не хватать; снова — только после того, как хватало и опять не хватило. Раньше оно ставилось в очередь на каждый
//! отказ кандидата: при темпе чата 3 с очередь росла, и сообщения шли минуты после того, как запас исправлен.
//! Места отказа (core/{precheck, precheck_par, buy_replan}.rs) не меняются: они ставят уведомление в очередь, как раньше, а
//! разбирает его уже фон очереди (notify/dispatch.rs deliver → take):
//! - в тексте отказа кошелька нет, но есть его остаток и газ сделки: остатки кошельков читаются с узла (своей задачей), кошелёк —
//!   тот, у кого такой остаток. Остаток уже другой — отказ устарел, следующий придёт с новым. Остаток, о котором уже сказано,
//!   узел не спрашивает;
//! - сообщение перед отправкой проверяется ещё раз (notify/still.rs): хватает или запас risk.min_bnb_balance изменён — не уходит.
//!   Не ушло (и сбой Telegram) — следующий отказ скажет снова;
//! - «хватало» видит сверка балансов по своим же чтениям (round): остаток не меньше запаса + газа той сделки, о которой сказано;
//! - причина не про остаток (не задана настройка, сбой чтения баланса) — раз на площадку, снова — после сверки, где остаток
//!   прочитан; «нет кошелька в маппинге» — раз за запуск.
//!
//! Журнал отказов и сверки прежний. Память — на процесс: после перезапуска о стоящей нехватке скажет снова.
//! Кто вызывает: notify/dispatch.rs (take), core/reconcile.rs (serve, round).
//! От чего зависит: low_gas_read.rs, precheck.rs (bnb_enough), gas_ticker.rs, dex_account.rs (NO_WALLET), notify/{still, dispatch_queue}.rs, gateway.
//! Настройки: risk.min_bnb_balance, dex.gas_ticker [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use rust_decimal::Decimal;
use tokio::runtime::{Handle, Id};

use crate::core::types::{Balance, DexAccountId, VenueId};
use crate::notify::alert_card::Snap;
use crate::notify::human::qty;
use crate::notify::still;

use super::engine::{Core, Inner, lk};
use super::low_gas_read::{Hint, gas_of, parse, reserve};

/// Код уведомления (notify/catalog.rs).
pub const CODE: &str = "risk.low_bnb";

/// Кошелёк, о котором сказано: газ той сделки и последний показанный остаток.
struct Short {
    need: Decimal,
    have: String,
}

#[derive(Default)]
struct State {
    /// (площадка, кошелёк).
    short: HashMap<(String, String), Short>,
    /// (площадка, причина без цифр) — причины не про остаток.
    told: HashSet<(String, String)>,
    /// Площадка, чьи кошельки сейчас читаются, и последний отказ, пришедший за это время.
    busy: HashMap<String, Option<Hint>>,
    /// (площадка, остаток), которого нет ни у одного кошелька: до следующей сверки узел о нём не спрашивается.
    alien: HashSet<(String, String)>,
}

impl State {
    fn known(&self, v: &str, h: &Hint) -> bool {
        self.short.iter().any(|(k, s)| k.0 == v && s.have == h.have) || self.alien.contains(&(v.to_string(), h.have.clone()))
    }
}

type Shared = Arc<Mutex<State>>;

/// Ядро и память по рантаймам tokio (в работе бота рантайм один; у тестов — свой у каждого), как у notify/queue.rs.
static HOMES: LazyLock<Mutex<HashMap<Id, (Weak<Inner>, Shared)>>> = LazyLock::new(Default::default);

/// Ядро и память этого рантайма. None — сверка не запущена: уведомление идёт, как раньше. Ошибок нет.
fn home() -> Option<(Core, Shared)> {
    let id = Handle::try_current().ok()?.id();
    let (core, st) = lk(&HOMES).get(&id).cloned()?;
    Some((Core { inner: core.upgrade()? }, st))
}

/// Начало работы: уведомления этого рантайма разбирает это ядро. Ошибок нет.
pub fn serve(core: &Core) {
    if let Ok(rt) = Handle::try_current() {
        lk(&HOMES).insert(rt.id(), (Arc::downgrade(&core.inner), Shared::default()));
    }
}

/// Уведомление CODE дошло до отправки (фон очереди, см. шапку). Принимает: площадку, текст. Возвращает: true — дальше его ведёт
/// этот файл; false — отправлять как есть. Ошибок нет.
pub fn take(venue: Option<&str>, text: &str) -> bool {
    let Some(v) = venue.filter(|_| !still::own()) else { return false };
    let Some((core, st)) = home() else { return false };
    let Some(hint) = parse(text) else {
        let key = (v.to_string(), text.chars().filter(|c| !c.is_ascii_digit()).collect::<String>());
        if lk(&st).told.insert(key.clone()) {
            let undo = st.clone();
            say(&core, v, text.to_string(), Box::new(|| Box::pin(async { true })), move || {
                lk(&undo).told.remove(&key);
            });
        }
        return true;
    };
    let mut s = lk(&st);
    if s.known(v, &hint) {
        return true;
    }
    if let Some(next) = s.busy.get_mut(v) {
        *next = Some(hint);
        return true;
    }
    s.busy.insert(v.to_string(), None);
    drop(s);
    tokio::spawn(run(core, st, VenueId(v.to_string()), hint));
    true
}

/// Разбор отказов площадки по одному; пришедшие за время чтения — только последний. Ошибок нет.
async fn run(core: Core, st: Shared, v: VenueId, mut hint: Hint) {
    loop {
        look(&core, &st, &v, &hint).await;
        let mut s = lk(&st);
        let next = s.busy.get_mut(&v.0).and_then(Option::take);
        match next {
            Some(next) if !s.known(&v.0, &next) => hint = next,
            _ => {
                s.busy.remove(&v.0);
                return;
            }
        }
    }
}

/// Чей это остаток (см. шапку) и сказано ли о нём. Ошибок нет.
async fn look(core: &Core, st: &Shared, v: &VenueId, h: &Hint) {
    let wallets = core.inner.deps.settings.accounts().wallets();
    let all = futures_util::future::join_all(wallets.iter().map(|w| gas_of(core, v, &w.id))).await;
    let (mut found, sure) = (false, all.iter().all(Option::is_some));
    for (w, have) in wallets.iter().zip(all) {
        let Some(have) = have.filter(|x| qty(*x) == h.have) else { continue };
        found = true;
        let _ = judge(core, st, v, (&w.id, &format!("{} «{}»", v.0, w.name)), have, h.need); // причина уже в сообщении
    }
    if !found && sure {
        lk(st).alien.insert((v.0.clone(), h.have.clone()));
    }
}

/// Хватает ли кошельку `have` на запас и газ сделки `need`; не хватает и об этом не сказано — сообщение. Ошибки: текст причины.
fn judge(core: &Core, st: &Shared, v: &VenueId, (wallet, label): (&str, &str), have: Decimal, need: Decimal) -> Result<(), String> {
    let settings = &core.inner.deps.settings;
    let (gas, min) = (super::gas_ticker::at(settings, v)?, reserve(core, v)?);
    let key = (v.0.clone(), wallet.to_string());
    let mut s = lk(st);
    if s.short.get(&key).is_some_and(|x| have >= min + x.need) {
        s.short.remove(&key);
    }
    let r = super::precheck::bnb_enough(label, &gas, have, min, need);
    let Err(why) = &r else { return r };
    if let Some(x) = s.short.get_mut(&key) {
        x.have = qty(have);
        return r;
    }
    s.short.insert(key.clone(), Short { need, have: qty(have) });
    drop(s);
    let (c, place, w) = (core.clone(), v.clone(), wallet.to_string());
    let check: still::Check = Box::new(move || {
        let (c, place, w) = (c.clone(), place.clone(), w.clone());
        // Не прочитан остаток — повод остаётся.
        Box::pin(async move { reserve(&c, &place) == Ok(min) && gas_of(&c, &place, &w).await.is_none_or(|x| x < min + need) })
    });
    let undo = st.clone();
    say(core, &v.0, super::gas_ticker::low_gas_text(settings, v, why), check, move || {
        lk(&undo).short.remove(&key);
    });
    r
}

/// Сообщение — в очередь уведомлений; не ушло — `undo`. Ошибок нет.
fn say(core: &Core, v: &str, text: String, check: still::Check, undo: impl FnOnce() + Send + 'static) {
    let n = core.inner.deps.notifier.clone();
    let (own, venue) = (n.clone(), v.to_string());
    n.later(CODE, Some(v), Snap::default(), async move {
        if !still::deliver(&own, CODE, &venue, &text, check).await {
            undo();
        }
    });
}

/// Круг сверки: остатки кошелька DEX прочитаны (см. шапку). Принимает: ядро, площадку, счёт, подпись строки, балансы. Ошибки: текст —
/// газа мало, не задан запас или тикер газа (сверка пишет его в журнал).
pub fn round(core: &Core, v: &VenueId, acc: Option<&DexAccountId>, label: &str, b: &[Balance]) -> Result<(), String> {
    let gas = super::gas_ticker::at(&core.inner.deps.settings, v)?;
    let have: Decimal = b.iter().filter(|x| x.asset == gas).map(|x| x.free).sum();
    let (Some(a), Some((_, st))) = (acc, home()) else {
        return super::precheck::bnb_enough(label, &gas, have, reserve(core, v)?, Decimal::ZERO);
    };
    reserve(core, v)?;
    let mut s = lk(&st);
    s.alien.retain(|x| x.0 != v.0);
    s.told.retain(|x| x.0 != v.0 || x.1.contains(super::dex_account::NO_WALLET));
    drop(s);
    judge(core, &st, v, (&a.0, label), have, Decimal::ZERO)
}
