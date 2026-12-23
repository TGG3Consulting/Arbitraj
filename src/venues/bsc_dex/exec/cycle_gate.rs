//! Файл: venues/bsc_dex/exec/cycle_gate.rs
//! Что делает: гейт и выбор формы исполнения цикла DEX ↔ DEX (решения 86, 124).
//! - Гейт dex_dex.execute (решение 86): не задано / нет — цикл только сигнал, сделки нет («всё под контролем человека»).
//! - Форма (решение 124): (b) свой исполнитель ArbExecutor одной транзакцией — если задан exec.executor_address и КАЖДЫЙ
//!   шаг цикла — вид шага исполнителя (pools/exec_kind.rs::via_executor, exec/executor/entry.rs::supported; та же
//!   проверка, что у маршрута ноги — exec/executor/mod.rs::takes) — предпочтительно: атомарна сама, любые семейства,
//!   без пыли; (a) бандл свопов cycle_bundle (решения 84, 86) — если все шаги идут через Universal Router (tradable, не
//!   форк, задан dex.universal_router) и ВСЕ включённые каналы отправки бандловые (решение 121 B3,
//!   send::planned_bundle_ok; решение 299: при send.bundle_skip_single = да — хотя бы один бандловый, одиночные
//!   исключаются из отправки бандла); иначе — NoRoute с причинами обеих форм (цикл остаётся сигналом).
//! - Ревью t181 (Н3): цикл с шагом пула менеджера (V4 / Infinity — шаги исполнителя v3), собираемый бандлом (a), — бандлом,
//!   как у кошелька v2; исполнитель v3 — только когда бандла нет.
//!
//! - Решение 584: нативный Uniswap V4 — бандл только при воротах UR (guard_ur); шаг исполнителя / займа — entry::fits
//!   (исполнитель v7, класс «нативный без крючка»).
//! - Решение 566 (К6): form_of — сигнал режима займа идёт только формой Flash (заёмщик кошелька), иначе отказ до отправки.
//!
//! Кто вызывает: exec/{cycle_trade, cycle_dry, cycle_bundle}.rs, quote/cycle_cost.rs.
//! От чего зависит: exec/executor/{mod, entry}.rs, pools/{exec_kind, families}.rs, quote/route_calc.rs (Leg), send/mod.rs.
//! Настройки: dex_dex.execute, exec.executor_address [bsc_dex]; dex.universal_router [DEX]; channel.*,
//! send.bundle_skip_single (через send).

use super::super::pools::v4_native_gate::{self, Gate};
use alloy_primitives::Address;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::pools::exec_kind;
use super::super::quote::route_calc::Leg;
use super::super::send;
use super::executor::{self, entry};

/// Форма исполнения цикла.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Одна транзакция через исполнитель ArbExecutor по этому адресу.
    Executor(Address),
    /// Атомарный бандл свопов через Universal Router (решение 84).
    Bundle,
    /// Решение 566: одна транзакция заёмщика FlashCycle кошелька (адрес заёмщика, его исполнитель) — режим займа.
    Flash(Address, Address),
}

impl Form {
    /// Подпись формы для журнала, карточки и сухой сделки. Ошибок нет.
    pub fn text(&self) -> String {
        match self {
            Form::Executor(x) => format!("цикл: исполнитель {x:#x}"),
            Form::Bundle => "цикл: бандл свопов".into(),
            Form::Flash(b, _) => format!("цикл: займ через заёмщик {b:#x}"),
        }
    }
}

/// Включено ли АВТО-ИСПОЛНЕНИЕ циклов DEX ↔ DEX (решение 86). Не задано — выключено: цикл только сигнал. Ошибок нет.
pub fn execute_enabled(ctx: &Ctx) -> bool {
    ctx.flag("dex_dex.execute").unwrap_or(false)
}

/// Гейт исполнения цикла: выключено (по умолчанию) — сделки нет (сигнал). Ошибки: NoRoute — гейт закрыт.
pub fn require_execute(ctx: &Ctx) -> GatewayResult<()> {
    if execute_enabled(ctx) {
        Ok(())
    } else {
        Err(ctx.err(
            ErrorCode::NoRoute,
            "авто-исполнение циклов DEX ↔ DEX выключено (dex_dex.execute) — цикл только сигнал",
        ))
    }
}

/// Хоп цикла исполним бандлом v1 (через Universal Router). Ошибки: NoRoute — не-tradable семейство или форк (classic
/// V2 Router — следующая фаза); NotConfigured — у DEX не задан dex.universal_router.
pub fn guard_ur(ctx: &Ctx, leg: &Leg) -> GatewayResult<()> {
    let f = leg.entry.family;
    if !f.tradable {
        let why = format!(
            "цикл проходит через {} без своего пути исполнения — это сигнал, бандлом не исполняется",
            f.id
        );
        return Err(ctx.err(ErrorCode::NoRoute, why));
    }
    if f.fork {
        let why = format!(
            "хоп цикла через форк {} (свой classic V2 Router) в бандле цикла v1 не собирается — следующая фаза",
            f.id
        );
        return Err(ctx.err(ErrorCode::NoRoute, why));
    }
    // Решение 584: нативный Uniswap V4 — бандлом UR только при воротах UR (S ∧ G_rec); иначе исполнитель v7 / займ.
    if !v4_native_gate::allows(ctx, &leg.entry, Gate::Ur) {
        return Err(ctx.err(ErrorCode::NoRoute, v4_native_gate::refusal(ctx, &leg.entry, Gate::Ur)));
    }
    ctx.dex_addr("dex.universal_router", f.id)?;
    Ok(())
}

/// Выбор формы: исполнитель, иначе бандл, иначе отказ с причинами. Принимает: ноги цикла. Ошибки: NoRoute (обе формы
/// не годятся — причины обеих), Internal (адрес исполнителя кошелька не читается).
pub fn form(ctx: &Ctx, legs: &[Leg]) -> GatewayResult<Form> {
    if legs.len() > 1
        && legs
            .iter()
            .any(|leg| leg.entry.family.variant.external_algebra_swap())
    {
        return Err(ctx.err(
            ErrorCode::NoRoute,
            "В цикле Nami может изменить ликвидность другой ноги",
        ));
    }
    // Аудит 28.11.2026: бандл — только при dex.gas_mode = legacy (quote/graph_exec.rs bundle_gas_ok; та же причина,
    // что у отказа exec/bundle_send.rs) — у Base / Ethereum цикл не выбирает и не меряет неотправляемую форму.
    let bundle = || match legs.iter().find_map(|l| guard_ur(ctx, l).err()) {
        Some(e) => Err(e.message),
        None => super::super::quote::graph_exec::bundle_gas_ok(ctx)
            .and_then(|()| send::planned_bundle_fits(ctx, legs.len())),
    };
    // Ревью t181 (Н3, как quote/graph_exec.rs bundle_first): цикл с шагом пула менеджера (V4 / Infinity), который
    // собирается прежним бандлом, идёт бандлом — как у кошелька v2; исполнитель v3 — там, где бандла нет.
    let singleton = legs
        .iter()
        .any(|l| l.entry.family.executor_kind.is_some_and(|k| k.singleton()));
    let atomic = legs.first().is_some_and(|l| {
        crate::settings::cycle_cash::read(&ctx.settings, ctx.place.id)
            .ok()
            .flatten()
            .is_some_and(|p| p.token == l.token_in)
    });
    if !atomic && singleton && bundle().is_ok() {
        return Ok(Form::Bundle);
    }
    let exec_why = match executor::address(ctx)? {
        None => format!(
            "у кошелька «{}» не развёрнут исполнитель ArbExecutor (экран «Маппинг кошельков»)",
            ctx.wallet_name()
        ),
        Some(x) => match legs.iter().find_map(|l| step_why(ctx, l)) {
            None => return Ok(Form::Executor(x)),
            Some(w) => w,
        },
    };
    if atomic {
        return Err(ctx.err(
            ErrorCode::NoRoute,
            format!(
                "Для расчётной монеты {} нужен атомарный исполнитель: {exec_why}",
                super::super::place_label::quote(ctx)
            ),
        ));
    }
    let bundle_why = match bundle() {
        Ok(()) => return Ok(Form::Bundle),
        Err(w) => w,
    };
    let why = format!("цикл не исполним: исполнитель — {exec_why}; бандл — {bundle_why}");
    Err(ctx.err(ErrorCode::NoRoute, why))
}

/// Решение 566 (К6, 4.9): форма сделки по сигналу. Сигнал режима займа (cycle.flash задан) — только допущенный заёмщик
/// кошелька окружения (Ctx::borrower) и каждый шаг — шаг его исполнителя; заёмщика нет — отказ до отправки «режим
/// сменился — пересчёт». flash = None — прежний выбор (form). Ошибки: NoRoute, как у form.
pub fn form_of(ctx: &Ctx, legs: &[Leg], flash: bool) -> GatewayResult<Form> {
    if !flash {
        return form(ctx, legs);
    }
    let Some((b, x, _)) = ctx.borrower() else {
        let why = format!("режим сменился — пересчёт: у кошелька «{}» нет допущенного заёмщика FlashCycle", ctx.wallet_name());
        return Err(ctx.err(ErrorCode::NoRoute, why));
    };
    match legs.iter().find_map(|l| step_why(ctx, l)) {
        None => Ok(Form::Flash(b, x)),
        Some(w) => Err(ctx.err(ErrorCode::NoRoute, format!("цикл займа не исполним исполнителем заёмщика: {w}"))),
    }
}

/// Почему шаг не идёт исполнителем (None — идёт): у вида пула нет шага исполнителя или пул внутри менеджера.
fn step_why(ctx: &Ctx, l: &Leg) -> Option<String> {
    let f = l.entry.family;
    if !exec_kind::via_executor(ctx, f) {
        return Some(format!("{}: у вида пула нет шага исполнителя", f.id));
    }
    entry::fits(ctx, &l.entry).err()
}
