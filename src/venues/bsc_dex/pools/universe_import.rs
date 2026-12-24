//! Файл: venues/bsc_dex/pools/universe_import.rs
//! Что делает: решение 616, п. 7 (было: интерфейс импорта решения 563 без источника) — старые пулы видов без перечисления
//! по состоянию (V3 и форки, Algebra, Uniswap V4, Infinity CL): обход менеджеров позиций (dex.position_manager DEX) по
//! номерам на голове СВОЕГО узла — номер → пул (universe_npm.rs), дальше как у любого пула вселенной: предотбор по
//! ликвидности и проверка вида. Внешних источников нет.
//! - Фон: своя задача рядом с проходом волн (universe_old.rs), очередь служб (уступает сделке и проверкам рынка), темп
//!   dex_dex.universe_rps, пачка dex_dex.universe_batch. Перед ордером не читается ничего.
//! - Найденный пул СНАЧАЛА пишется в базу «не оценён» (universe_unrated.rs), потом сдвигается место обхода (uni_last,
//!   «import»): обрыв в любой миг не теряет ни одного, после старта не оценённые проходят предотбор. Перезапуск отступает
//!   на REREAD пачек (столько может ждать в канале). Следующий обход читает только новые номера.
//! - Память: хеши уже найденных пулов прохода (не больше SEEN_MAX, ≈ 20 МБ), сами пулы — только в канале.
//! - Сняли или сменили dex.position_manager — обход вида останавливается на следующей пачке.
//! - Менеджер сверяется с фабрикой (менеджером пулов) этой DEX вызовом; не сошёлся или адрес не задан — вид пропущен,
//!   причина — на экране вселенной и в журнале. Ethereum — без обхода: вся история событий есть на своём узле (хвост);
//!   сеть не задана (dex.evm_chain_id) — без обхода.
//!
//! Чего обход не находит: пулы без NFT-позиций (ликвидность мимо менеджера), Infinity Bin, Balancer V2, виды без менеджера.
//! Кто вызывает: pools/universe_old.rs.
//! От чего зависит: ctx.rs, node/call.rs, parts_universe.rs, pools/{universe_npm, universe_enum, universe_store,
//! universe_waves, universe_wave2, universe_unrated, families}.rs.
//! Настройки: dex.position_manager, dex.factory, dex.pool_manager [DEX]; dex_dex.universe_batch, dex.multicall3.

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use tokio::sync::{Notify, mpsc};

use crate::gateway::errors::GatewayResult;
use crate::settings::evm_profiles::ETHEREUM_MAINNET;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::families::{self, Family};
use super::universe_enum::{Answer, aggregate, chunked};
use super::universe_npm::{self as npm, Form, INpm, Key};
use super::universe_store::{self as store, SRC_IMPORT, UniPool};
use super::{universe_queue, universe_unrated};
use super::universe_wave2::Fails;
use super::universe_waves::{Cfg, progress, wake};

/// Предел памяти о найденных пулах прохода (≈ 9 байт на запись); полон — сбрасывается, повтор пула безвреден.
const SEEN_MAX: usize = 1_000_000;
/// На сколько пачек отступить после перезапуска: канал найденного — 16 кусков, один у читателя, один в руках.
const REREAD: u64 = 18;

/// Память прохода о найденных пулах вида.
#[derive(Default)]
struct Seen(HashSet<u64>, RandomState);

impl Seen {
    /// Новый ли пул (запоминается). Ошибок нет.
    fn new_key(&mut self, k: &Key) -> bool {
        if self.0.len() >= SEEN_MAX {
            self.0.clear();
        }
        self.0.insert(self.1.hash_one(k))
    }
}

/// Обход вида: менеджер позиций и чьи его пулы (фабрика или менеджер пулов).
pub struct Src {
    pub form: Form,
    pub npm: Address,
    pub owner: Address,
}

/// Почему обхода у этой площадки нет (None — есть). Ошибок нет.
pub fn off(ctx: &Ctx) -> Option<&'static str> {
    match ctx.chain_id() {
        None => Some("старые пулы не обходятся: сеть площадки не задана (dex.evm_chain_id)"),
        Some(ETHEREUM_MAINNET) => Some("старые пулы — из событий своего узла (вся история)"),
        Some(_) => None,
    }
}

/// Обход всех видов (см. шапку). `head` — голова прохода (блок строки пула). Причины пропуска — в состояние службы (экран)
/// и журнал; сбой узла вида — в `fails` (обход повторится с места). Ошибок нет.
pub async fn run(ctx: &Ctx, u: &Universe, cfg: &Cfg, head: u64, (found, kick): (&mpsc::Sender<Vec<UniPool>>, &Notify), fails: &mut Fails) {
    if let Some(why) = off(ctx) {
        return u.note(|s| s.import = Some(why.into()));
    }
    let (mut going, mut skipped) = (Vec::new(), Vec::new());
    for f in families::all(ctx) {
        let Some(form) = npm::form(f) else { continue };
        match source(ctx, f, form).await {
            Ok(Ok(src)) => going.push((f, src)),
            Ok(Err(why)) => skipped.push(format!("{}: {why}", f.id)),
            Err(e) => fails.note(ctx, f.id, e).await,
        }
    }
    let ids: Vec<&str> = going.iter().map(|(f, _)| f.id).collect();
    let mut note = format!("старые пулы — по менеджерам позиций: {}", if ids.is_empty() { "нет".into() } else { ids.join(", ") });
    if !skipped.is_empty() {
        note += &format!("; пропущены: {}", skipped.join("; "));
        ctx.log(Level::Warn, super::universe::KIND, format!("вселенная DEX ↔ DEX: {note}"), None).await;
    }
    u.note(|s| s.import = Some(note));
    for (f, src) in going {
        if let Err(e) = scan(ctx, u, cfg, (f, &src), head, (found, kick)).await {
            fails.note(ctx, f.id, e).await;
        }
    }
}

/// Менеджер вида, сверенный на узле. Возвращает: Ok(Ok) — обходить; Ok(Err) — вид пропущен, причина. Ошибки: узел.
async fn source(ctx: &Ctx, f: &Family, form: Form) -> GatewayResult<Result<Src, String>> {
    let Ok(at) = ctx.dex_addr("dex.position_manager", f.id) else {
        return Ok(Err("dex.position_manager не задан".into()));
    };
    let (name, call) = form.owner();
    let Ok(owner) = ctx.dex_addr(name, f.id) else {
        return Ok(Err(format!("{name} не задан")));
    };
    let mc = ctx.addr("dex.multicall3")?;
    let got = aggregate(ctx, mc, &[(at, call)]).await?;
    Ok(match got.first().and_then(super::universe_enum::decode_addr) {
        Some(a) if a == owner => Ok(Src { form, npm: at, owner }),
        Some(a) => Err(format!("менеджер {at:#x} работает с {a:#x}, а не с {name} {owner:#x}")),
        None => Err(format!("контракт {at:#x} не ответил, чей он")),
    })
}

/// Номер за последним существующим. У V3 / Algebra номер последней позиции перечисления ERC-721: удаление ставит на место
/// сожжённой последнюю, поэтому последняя по месту может быть не самой новой — новее догонит следующий проход. Ошибки: узел.
async fn end(ctx: &Ctx, mc: Address, s: &Src) -> GatewayResult<u64> {
    let ask = |d: Vec<u8>| [(s.npm, Bytes::from(d))];
    let num = |a: Vec<Answer>| a.first().and_then(|x| x.as_ref().ok()).and_then(|b| INpm::totalSupplyCall::abi_decode_returns(b).ok());
    if s.form.by_id() {
        let n = num(aggregate(ctx, mc, &ask(INpm::nextTokenIdCall {}.abi_encode())).await?);
        return Ok(n.map_or(0, |n| n.saturating_to()));
    }
    let Some(n) = num(aggregate(ctx, mc, &ask(INpm::totalSupplyCall {}.abi_encode())).await?).filter(|n| !n.is_zero()) else {
        return Ok(0);
    };
    let last = ask(INpm::tokenByIndexCall { index: n - U256::from(1) }.abi_encode());
    Ok(num(aggregate(ctx, mc, &last).await?).map_or(0, |n| n.saturating_to::<u64>().saturating_add(1)))
}

/// Обход одного вида от места чтения до конца. Ошибки: узел, база (место сохранено).
async fn scan(ctx: &Ctx, u: &Universe, cfg: &Cfg, (f, s): (&Family, &Src), head: u64, (found, kick): (&mpsc::Sender<Vec<UniPool>>, &Notify)) -> GatewayResult<()> {
    let to = end(ctx, cfg.mc, s).await?;
    let mut at = store::last(ctx, f.id, SRC_IMPORT).await?.unwrap_or(1).saturating_sub(REREAD * cfg.batch).max(1);
    let mut seen = Seen::default();
    while at < to {
        if ctx.dex_addr("dex.position_manager", f.id).ok() != Some(s.npm) {
            let why = format!("; {}: обход остановлен на номере {at} — dex.position_manager снят или изменён", f.id);
            u.note(|x| x.import.get_or_insert_default().push_str(&why));
            return Ok(());
        }
        let n = cfg.batch.min(to - at);
        let keys: Vec<Key> = keys(ctx, cfg, s, (at, n)).await?.into_iter().filter(|k| seen.new_key(k)).collect();
        let rows = pools(ctx, cfg, s, &keys, f.id, head).await?;
        let k = rows.len();
        // Стоящие в очереди предотбора второй раз не идут и отметку «не оценён» заново не получают: она у них есть или её
        // только что снял предотбор (616-3). Новые — в базу до сдвига места и до канала.
        let rows = u.unrated.enter(rows);
        if !rows.is_empty() {
            if let Err(e) = universe_unrated::add(ctx, &rows).await {
                u.unrated.leave(&universe_queue::ids(&rows), &[]);
                return Err(e);
            }
            wake(u, kick);
            let _ = found.send(rows).await;
        }
        at += n;
        store::set_last(ctx, f.id, SRC_IMPORT, at).await?;
        u.note(|x| progress(x, f.id, SRC_IMPORT, k, at, Some(to)));
    }
    Ok(())
}

/// Пулы живых позиций номеров [from, from + n). Ошибки: узел.
pub async fn keys(ctx: &Ctx, cfg: &Cfg, s: &Src, (from, n): (u64, u64)) -> GatewayResult<Vec<Key>> {
    let calls: Vec<(Address, Bytes)> = (from..from + n).map(|i| (s.npm, s.form.first(i))).collect();
    let got = aggregate(ctx, cfg.mc, &calls).await?;
    if !s.form.by_id() {
        return Ok(got.iter().filter_map(|a| s.form.position(a)).collect());
    }
    let live: Vec<(Address, Bytes)> =
        (from..).zip(&got).filter(|(_, a)| npm::alive(a)).map(|(i, _)| (s.npm, npm::info(i))).collect();
    Ok(aggregate(ctx, cfg.mc, &live).await?.iter().filter_map(npm::info_key).collect())
}

/// Адреса и токены пулов `keys`. Ошибки: узел.
pub async fn pools(ctx: &Ctx, cfg: &Cfg, s: &Src, keys: &[Key], family: &str, block: u64) -> GatewayResult<Vec<UniPool>> {
    let calls: Vec<(Address, Bytes)> = keys.iter().map(|k| npm::ask(k, s.owner, s.npm)).collect();
    let got = chunked(ctx, cfg.mc, cfg.batch as usize, &calls).await?;
    let row = |(k, a): (&Key, &Answer)| {
        let (address, id, x, y) = npm::pool(s.form, k, s.owner, a)?;
        let source = SRC_IMPORT.to_string();
        Some(UniPool { family: family.into(), address, token0: x, token1: y, source, block, live: true, id, multi: false, cand: None })
    };
    Ok(keys.iter().zip(&got).filter_map(row).collect())
}
