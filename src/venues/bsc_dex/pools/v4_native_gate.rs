//! Файл: venues/bsc_dex/pools/v4_native_gate.rs
//! Что делает: решение 584 — ЕДИНСТВЕННЫЙ владелец ворот пула Uniswap V4 с нативной currency0 (pools/v4_native.rs
//! is_native): где такой пул можно брать. Чистые функции над снимками настроек, кошельков и записей (без узла):
//! - S = dex.v4_native_exec [DEX пула] (да/нет, не задана = нет) — главный включатель: без S нативный пул не пробуется и не
//!   торгуется НИКАК (UR, исполнитель, займ); G_rec и G_v7 — только «умеет»;
//! - G_rec — Universal Router сети принят записью З3 (pools/v4_native_ur.rs rec);
//! - G_v7(ctx) — исполнитель окружения (exec_info: кошелёк счёта / «Пробы» / заёмщик) — v7 и класс «19 нативный без
//!   крючка» принят записью v7 сети (одно правило со сделкой: exec/executor/entry.rs fits_ok → pool_gate.rs);
//! - venue_v7 — у площадки есть кошелёк (или его заёмщик) с G_v7: все кошельки строк «Маппинга кошельков» площадки и
//!   списка DEX ↔ DEX; cycle_v7 — то же только по кошелькам DEX ↔ DEX и их заёмщикам (отбор кругов идёт в окружении
//!   площадки, а кошелёк круга выбирается при сделке — там точная проверка формы, exec/cycle_gate.rs).
//! Предикаты (design.md §1), не нативный пул — всегда да:
//! | ur    | S ∧ G_rec                                     | Universal Router: проба, классика, умный, бандл (select — по умолчанию) |
//! | exec  | S ∧ (G_rec ∨ G_v7(ctx))                       | варианты исполнителя графа CEX ↔ DEX (graph_legs → graph_executor)       |
//! | cycle | S ∧ (cycle_v7 ∨ G_rec ∧ бандл разрешён)       | отбор кругов, ноги и цена круга (точно — форма при сделке)               |
//! | graph | S ∧ (G_rec ∨ venue_v7)                        | граф CEX ↔ DEX (graph_top: сторона нативного пула «плохая» без него)     |
//! Причина отказа при S = нет — прежний текст v4_native::refusal (как в 583); при S = да — что именно не умеет.
//! Строка ключа графа (DEX с S = да, исполнители кошельков) — pools/v4_native_stamp.rs.
//! Кто вызывает: pools/{verify_v4, index_pass}.rs (дополнение И), quote/select_gate.rs (usable_via), pools/{graph, graph_eval, v4_native_stamp}.rs, quote/cycle_grade.rs,
//! exec/chain_native.rs, quote/graph_exec.rs, quote/graph_executor.rs, exec/cycle_gate.rs, quote/cycle_cost.rs.
//! От чего зависит: pools/{v4_native, v4_native_ur, registry}.rs, exec/executor/entry.rs (fits_ok), quote/graph_exec.rs
//! (bundle_gas_ok), settings/accounts (строки площадки, список DEX ↔ DEX), ctx.rs.
//! Настройки: dex.v4_native_exec [DEX пула] — только чтение.

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

use alloy_primitives::Address;

use crate::core::types::PoolRef;
use crate::settings::accounts::ROW_DEX_DEX;
use crate::settings::accounts::edit_flash::is_dex_dex;

use super::super::ctx::Ctx;
use super::families::Family;
use super::registry::Entry;
use super::v4_native::{is_native, refusal as old_refusal};

/// Настройка-включатель S.
pub const SWITCH: &str = "dex.v4_native_exec";

/// Чьими воротами пул берётся (design.md §2: потребитель → предикат).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Universal Router (классика, умный, бандл, проба) — по умолчанию.
    Ur,
    /// Варианты исполнителя (графа CEX ↔ DEX) — исполнитель окружения или Universal Router.
    Exec,
    /// Круги DEX ↔ DEX (отбор, ноги, цена) — исполнитель v7 кошелька DEX ↔ DEX / заёмщика или бандл UR.
    Cycle,
    /// Граф CEX ↔ DEX — Universal Router или исполнитель v7 любого кошелька площадки.
    Graph,
}

/// Что делает: S — включатель нативного V4 у DEX пула. Ошибок нет: не задана — нет.
pub fn switched(ctx: &Ctx, e: &Entry) -> bool {
    ctx.dex_flag(SWITCH, e.family.id).unwrap_or(false)
}

/// Что делает: S по id DEX (pools/verify_v4.rs, pools/index_pass.rs — до записи реестра). Ошибок нет: не задана — нет.
pub fn switched_id(ctx: &Ctx, id: &str) -> bool {
    ctx.dex_flag(SWITCH, id).unwrap_or(false)
}

/// Что делает: дополнение И — обёртка кандидату проверки ключа (pools/verify_v4.rs): Infinity CL / Bin — только при S его
/// DEX, прочим — как есть (Uniswap V4 — как до дополнения). Ошибок нет.
pub fn inf_wrapped(ctx: &Ctx, f: &Family, wrapped: Option<Address>) -> Option<Address> {
    let off = super::v4_native::applies_inf(f) && !switched_id(ctx, f.id);
    wrapped.filter(|_| !off)
}

/// Что делает: обёртка для строк справочника со встречной 0x0 у DEX `key`; None — строки не берутся. Решение 687:
/// Uniswap V4 и Infinity — при S = да (раньше — только Infinity); Ekubo — всегда (ekubo_native.rs). Ошибок нет.
pub fn native_dir(ctx: &Ctx, key: &str) -> Option<Address> {
    let kind = ctx.dex_text("dex.kind", key).ok()?;
    let take = match kind.trim() {
        "uniswap_v4" | "pancakeswap_infinity_cl" | "pancakeswap_infinity_bin" => switched_id(ctx, key),
        "ekubo" | "ekubo_v2_router" => true,
        _ => false,
    };
    take.then(|| ctx.addr("dex.native_wrapped").ok()).flatten()
}

/// Нативные пулы, уже прошедшие через ворота: ссылка → id DEX (маршрут котировки DexRoute несёт только ссылку).
fn seen() -> &'static RwLock<HashMap<PoolRef, &'static str>> {
    static S: OnceLock<RwLock<HashMap<PoolRef, &'static str>>> = OnceLock::new();
    S.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Что делает: критик 584 (М1) — нативный пул записи реестра (pools/registry_index.rs index) — в память ссылка → DEX, чтобы
/// ur_closed знал пул, ещё не проходивший ворота в этом процессе. Не нативный — ничего. Ошибок нет.
pub fn note(e: &Entry) {
    if is_native(e) && !seen().read().unwrap_or_else(|p| p.into_inner()).contains_key(&e.pool.reference) {
        seen().write().unwrap_or_else(|p| p.into_inner()).insert(e.pool.reference.clone(), e.family.id);
    }
}

/// Что делает: шаг маршрута — нативный пул без ворот UR (только исполнитель; quote/graph_exec.rs graph_form — форма
/// «бандл» → exec/executor takes). Пул, не проходивший ворота (не нативный), — нет. Ошибок нет.
pub fn ur_closed(ctx: &Ctx, r: &PoolRef) -> bool {
    let id = seen().read().unwrap_or_else(|p| p.into_inner()).get(r).copied();
    id.is_some_and(|id| !(ctx.dex_flag(SWITCH, id).unwrap_or(false) && super::v4_native_ur::rec_id(ctx, id)))
}

/// Что делает: G_rec — Universal Router сети принят записью (память кода — pools/v4_native_ur.rs). Ошибок нет.
pub fn rec(ctx: &Ctx, e: &Entry) -> bool {
    super::v4_native_ur::rec(ctx, e)
}

/// Что делает: G_v7(ctx) — шаг пула исполним исполнителем окружения (правило сделки, entry::fits_ok). Ошибок нет.
pub fn v7(ctx: &Ctx, e: &Entry) -> bool {
    super::super::exec::executor::entry::fits_ok(ctx, e)
}

/// Что делает: у кошелька id площадки окружения G_v7 — его исполнитель или (у кошелька DEX ↔ DEX) исполнитель его
/// допущенного заёмщика. Ошибок нет.
fn wallet_v7(ctx: &Ctx, id: &str, e: &Entry) -> bool {
    let mut w = ctx.with_account(id);
    if v7(&w, e) {
        return true;
    }
    // exec_info кошелька с заёмщиком — исполнитель заёмщика; Ctx.convert — собственный исполнитель кошелька.
    w.convert = !w.convert;
    v7(&w, e)
}

/// Что делает: venue_v7 — хоть у одного кошелька площадки (строки «Маппинга кошельков» и список DEX ↔ DEX) G_v7. Ошибок нет.
pub fn venue_v7(ctx: &Ctx, e: &Entry) -> bool {
    let acc = ctx.settings.accounts();
    let mut ids: Vec<String> = acc.rows_at(ctx.place.id).into_iter().map(|(_, w)| w).collect();
    ids.extend(acc.list_at(ROW_DEX_DEX, ctx.place.id));
    ids.sort();
    ids.dedup();
    ids.iter().any(|id| wallet_v7(ctx, id, e))
}

/// Что делает: cycle_v7 — хоть у одного кошелька DEX ↔ DEX площадки (или его заёмщика) G_v7. Ошибок нет.
pub fn cycle_v7(ctx: &Ctx, e: &Entry) -> bool {
    let acc = ctx.settings.accounts();
    let mut ids = acc.list_at(ROW_DEX_DEX, ctx.place.id);
    ids.extend(acc.rows_at(ctx.place.id).into_iter().filter(|(r, _)| is_dex_dex(r)).map(|(_, w)| w));
    ids.sort();
    ids.dedup();
    ids.iter().any(|id| wallet_v7(ctx, id, e))
}

/// Что делает: предикат ворот (см. шапку). Не нативный пул — да. Принимает: окружение, пул, ворота. Ошибок нет.
pub fn allows(ctx: &Ctx, e: &Entry, g: Gate) -> bool {
    if !is_native(e) {
        return true;
    }
    note(e); // запись не из реестра (проба, тест) — тоже в память
    if !switched(ctx, e) {
        return false;
    }
    match g {
        Gate::Ur => rec(ctx, e),
        Gate::Exec => rec(ctx, e) || v7(ctx, e),
        Gate::Cycle => {
            cycle_v7(ctx, e) || (rec(ctx, e) && super::super::quote::graph_exec::bundle_gas_ok(ctx).is_ok())
        }
        Gate::Graph => rec(ctx, e) || venue_v7(ctx, e),
    }
}

/// Что делает: причина отказа ворот (не горячий путь). S = нет — прежний текст v4_native::refusal (как в 583). Принимает:
/// окружение, пул, ворота. Возвращает: текст. Ошибок нет.
pub fn refusal(ctx: &Ctx, e: &Entry, g: Gate) -> String {
    let base = old_refusal(e).unwrap_or_default();
    if !switched(ctx, e) {
        return base;
    }
    let need = match g {
        Gate::Ur if super::v4_native_ur::unread(ctx, e.family.id) => {
            "код Universal Router по адресу DEX ещё не прочитан или не тот, что в записи (фоновая сверка)"
        }
        Gate::Ur => "Universal Router сети не принят записью нативного V4 (З3)",
        Gate::Exec => "нет ни Universal Router, принятого записью (З3), ни исполнителя v7 кошелька с принятым классом",
        Gate::Cycle => "у кошельков DEX ↔ DEX нет исполнителя v7 (или заёмщика с v7), а бандл Universal Router недоступен",
        Gate::Graph => "нет ни Universal Router, принятого записью (З3), ни исполнителя v7 у кошельков площадки",
    };
    format!(
        "{} {:?}: пул {} с нативной монетой (currency0 = адрес 0), {SWITCH} = да — {need} (решение 584)",
        e.family.id, e.pool.reference, super::v4_native::label(e)
    )
}

/// Что делает: причина первого пула набора, которого ворота не пускают (страховка после выбора). Ошибок нет.
pub fn first_refusal<'a>(ctx: &Ctx, entries: impl IntoIterator<Item = &'a Entry>, g: Gate) -> Option<String> {
    entries.into_iter().find_map(|e| check(ctx, e, g).err())
}

/// Что делает: ворота с причиной. Принимает: окружение, пул, ворота. Возвращает: Ok или причина. Ошибок иных нет.
pub fn check(ctx: &Ctx, e: &Entry, g: Gate) -> Result<(), String> {
    if allows(ctx, e, g) {
        Ok(())
    } else {
        Err(refusal(ctx, e, g))
    }
}
