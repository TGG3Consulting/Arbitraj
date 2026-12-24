//! Файл: venues/bsc_dex/check/facts_restore.rs
//! Что делает: решение 583 (часть A; суд Н1–Н3, Н5, Б3, R10, R11) — подъём фактов пробы с диска и шаг цикла налогов.
//! - restore: раз на процесс у рынка площадки и раз — у её вселенной (решение 631: ключи раздельные, строки общие; каждый берёт
//!   пулы СВОЕГО реестра, рыночные вселенная читает у рынка, check/state_peer.rs) при заданной check.facts_max_age_s, перед первым проходом: строки
//!   pool_facts и token_gas (facts_disk.rs); битая строка или другой номер формата — не поднимается (Warn один раз со
//!   счётом); истёкший (at + срок ≤ сейчас) — не поднимается, монета пула — ярус 0 пробы; пул ещё не в реестре — в «поздние»
//!   (поднимается при первой встрече, adopt); тождество (facts_disk.rs Ident) сверяется со свежими хэшами кода (один запрос
//!   на часть адресов, класс Check) — не совпало: не поднимается, ярус 0, счётчик. Годные — пачкой под замком писателя
//!   фактов (Checks::update_many: поколение +1 на пачку, Н5), origin Disk{at, block, expires = at + срок}, Probe не
//!   перетирается (И1).
//! - step (каждый шаг tax_cycle.rs): читает настройку (R11: сняли — Disk-факты снимаются, запись прекращается), даёт монеты
//!   с истёкшими Disk-фактами (в «Перепроверить», ярус 0; сам факт снимается — монета отдаётся один раз, Б4) и ближайший
//!   срок (сон до него) — таймеров на факт нет (Б3, R10).
//!
//! Кто вызывает: check/tax_cycle.rs.
//! От чего зависит: storage/venue_state.rs, check/facts_disk.rs, check/facts_gas.rs (газ перевода), check/facts_use.rs, check/state.rs, pools/listen.rs.
//! Настройки: check.facts_max_age_s [площадка DEX]; через facts_disk.rs — dex.verify_batch.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, Mutex};

use alloy_primitives::Address;
use chrono::{DateTime, Duration, Utc};

use crate::core::types::PoolRef;
use crate::storage::journal::Level;
use crate::storage::venue_state;

use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::facts_disk::{self, Fact};
use super::facts_use::{NAME, Origin};
use super::tax_progress::Pool;

/// Место, база и «вселенная ли», у которых подъём уже был (раз на процесс у каждого).
static DONE: LazyLock<Mutex<HashSet<(String, usize, bool)>>> = LazyLock::new(Default::default);

/// Пул этого реестра уже есть. Пул рынка для вселенной — не свой: его факт поднимает рынок (решение 631). Ошибок нет.
fn own(p: &Pools, r: &PoolRef) -> Option<Entry> {
    if p.reg.is_peer(r) { None } else { p.reg.get(r) }
}

/// Шаг цикла налогов: включение и срок по настройке, снятие при снятой настройке (R11). Возвращает: (монеты с истёкшими
/// Disk-фактами, ближайший срок). Ошибок нет.
pub fn step(p: &Pools) -> (Vec<Address>, Option<DateTime<Utc>>) {
    let disk = p.checks.facts();
    let age = p.ctx.int(NAME).ok();
    let was = disk.on.swap(age.is_some(), Ordering::AcqRel);
    disk.max_age_s.store(age.unwrap_or(0), Ordering::Release);
    // И9: площадка без настройки (и не было) — ни обхода фактов, ни очередей.
    if !was && age.is_none() {
        return (Vec::new(), None);
    }
    if age.is_none() {
        disk.clear_gas(); // R11 (В4 критики): газ перевода с диска — вместе с фактами пулов
    }
    let coin_of = |r: &PoolRef| p.reg.get(r).map(|e| e.coin);
    let (all, gone, next) = super::facts_use::scan(&p.checks, coin_of);
    if age.is_none() && !all.is_empty() {
        // R11 (Б1 критики): газ, налоги и обёртка с диска сбрасываются; все их монеты — в «Перепроверить» без фильтра.
        p.checks.for_each_disk(|r| super::facts_record::drop_disk(&p.checks, r));
        return (all, None);
    }
    // Б4 критики: истёкший факт снимается здесь же — его монета отдаётся один раз. Раньше он оставался, и монета, чей пул
    // не доходит до пробы (DEX выключена, вне предела пары, помеха), шла в «Перепроверить» по кругу без паузы.
    gone.iter().for_each(|(r, _)| super::facts_record::drop_disk(&p.checks, r));
    let coins: HashSet<Address> = gone.into_iter().map(|x| x.1).collect();
    disk.stale.lock().unwrap_or_else(|x| x.into_inner()).extend(coins.iter().copied());
    (coins.into_iter().collect(), next)
}

/// Подъём фактов (см. шапку). Ошибок нет: сбой базы или узла — запись в журнал, подъём повторит следующий цикл.
pub async fn restore(p: &Pools) {
    let Ok(age) = p.ctx.int(NAME) else { return };
    let key = (p.ctx.place.id.to_string(), p.ctx.journal.db().id(), p.checks.peer().is_some());
    if DONE.lock().unwrap_or_else(|x| x.into_inner()).contains(&key) {
        return;
    }
    let db = p.ctx.journal.db();
    let rows = match venue_state::list(db, p.ctx.place.id, facts_disk::KIND, "").await {
        Ok(r) => r,
        Err(e) => return warn(p, format!("факты пробы не прочитаны ({}): {e}", facts_disk::KIND)).await,
    };
    let now = Utc::now();
    let (mut bad, mut good) = (0usize, Vec::new());
    for (id, body) in rows {
        match (serde_json::from_str::<PoolRef>(&id), serde_json::from_str::<Fact>(&body)) {
            (Ok(r), Ok(f)) if f.v == facts_disk::FORMAT => {
                if !p.reg.is_peer(&r) {
                    good.push((r, f));
                }
            }
            _ => bad += 1,
        }
    }
    if bad > 0 {
        warn(p, format!("факты пробы с диска: битых строк или другого формата {bad} — не подняты")).await;
    }
    let disk = p.checks.facts();
    let expires = |f: &Fact| f.at + Duration::seconds(age as i64);
    let (alive, old): (Vec<_>, Vec<_>) = good.into_iter().partition(|(_, f)| expires(f) > now);
    disk.stale.lock().unwrap_or_else(|x| x.into_inner()).extend(old.iter().filter_map(|(r, _)| own(p, r).map(|e| e.coin)));
    let (here, late): (Vec<_>, Vec<_>) = alive.into_iter().partition(|(r, _)| own(p, r).is_some());
    disk.late.lock().unwrap_or_else(|x| x.into_inner()).extend(late);
    if adopt(p, here, age).await.is_err() {
        return;
    }
    super::facts_gas::load(p, age).await;
    DONE.lock().unwrap_or_else(|x| x.into_inner()).insert(key);
}

/// Поднимает факты пулов реестра: тождество со свежими хэшами, пачкой в память. Принимает: окружение, (пул, факт), срок.
/// Ошибки: хэши не прочитаны (журнал записан).
pub async fn adopt(p: &Pools, list: Vec<(PoolRef, Fact)>, age: u64) -> Result<(), ()> {
    let mut want: Vec<Address> = list.iter().flat_map(|(_, f)| f.id.hashes.keys().copied()).collect();
    want.sort();
    want.dedup();
    let disk = p.checks.facts();
    // Хэши — раз на процесс на адрес (память писателя), недостающие — одним запросом на часть.
    want.retain(|a| disk.writer.hash(a).is_none());
    match facts_disk::hashes(&p.ctx, &want).await {
        Ok(h) => disk.writer.remember(&h),
        Err(e) => {
            warn(p, format!("факты пробы с диска не подняты: хэши кода не прочитаны: {}", e.message)).await;
            return Err(());
        }
    }
    let (prog, mut take) = (p.checks.progress(), Vec::new());
    for (r, f) in list {
        let Some(e) = own(p, &r) else { continue };
        let mut now_id = facts_disk::ident(&p.ctx, &e);
        now_id.hashes = facts_disk::hashed(&e, &now_id)
            .into_iter()
            .filter_map(|a| disk.writer.hash(&a).map(|h| (a, h)))
            .collect::<BTreeMap<_, _>>();
        // Решение 631: строка без монеты — записана рынком до него; рынок её берёт, вселенная — нет.
        if f.id.coin.is_none() && p.checks.peer().is_none() {
            now_id.coin = None;
        }
        if now_id != f.id {
            prog.pool(Pool::Identity);
            disk.stale.lock().unwrap_or_else(|x| x.into_inner()).insert(e.coin);
            continue;
        }
        take.push((r, Arc::new(f)));
    }
    let expires = |f: &Fact| f.at + Duration::seconds(age as i64);
    let rows: Vec<(PoolRef, Arc<Fact>, Origin)> = take
        .into_iter()
        .map(|(r, f)| {
            let o = Origin::Disk { at: f.at, block: f.block, expires: expires(&f) };
            (r, f, o)
        })
        .collect();
    let refs: Vec<PoolRef> = rows.iter().map(|x| x.0.clone()).collect();
    // И1: под замком писателя фактов — Probe (свежая проба или откат) не перетирается; поколение +1 на пачку (Н5).
    // М7 критики: и свежая проба этого процесса, сделанная до включения настройки (origin у неё пустой), — probed.
    let wrote = p.checks.update_many(&refs, |i, f| {
        !disk.was_probed(&refs[i]) && super::facts_record::restore_one(f, &rows[i].1.out, rows[i].2)
    });
    let mut m = disk.facts.lock().unwrap_or_else(|x| x.into_inner());
    for ((r, f, _), w) in rows.into_iter().zip(wrote) {
        if w {
            prog.pool(Pool::Disk);
            m.insert(r, f);
        }
    }
    Ok(())
}

/// Поздние пулы (их не было в реестре при подъёме), уже появившиеся, — поднимаются (при первой встрече). Ошибок нет.
pub async fn late(p: &Pools) {
    let age = p.checks.facts().max_age_s.load(Ordering::Acquire);
    if !p.checks.facts().on() || p.checks.facts().late.lock().unwrap_or_else(|x| x.into_inner()).is_empty() {
        return;
    }
    let ready: Vec<(PoolRef, Fact)> = {
        let mut l = p.checks.facts().late.lock().unwrap_or_else(|x| x.into_inner());
        let keys: Vec<PoolRef> = l.keys().filter(|r| own(p, r).is_some()).cloned().collect();
        keys.into_iter().filter_map(|r| l.remove(&r).map(|f| (r, f))).collect()
    };
    let now = Utc::now();
    let ready: Vec<_> = ready.into_iter().filter(|(_, f)| f.at + Duration::seconds(age as i64) > now).collect();
    if !ready.is_empty() {
        let _ = adopt(p, ready, age).await;
    }
}

/// Запись в журнал (одна на текст за процесс — через сигналы площадки). Ошибок нет.
async fn warn(p: &Pools, msg: String) {
    p.signals.once(&p.ctx, Level::Warn, "dex.check_facts", msg).await;
}
