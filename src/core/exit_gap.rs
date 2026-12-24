//! Файл: core/exit_gap.rs
//! Что делает: решение 248 (техлид 10.11 по поручению Тиграна, кейс SMARS 10.11: монета 0xc0366a10…, mexc → bsc_dex,
//! две сделки за 10 часов с одним и тем же откатом продажи «мало на выходе» — налог продажи в сети выше модельного) —
//! бот учится на таком отказе. Адаптер DEX после отката продажи выхода «мало на выходе» замеряет реальный выход той
//! же продажи (симуляция с минимумом 1 ед. с реального баланса кошелька — exec/executor/remeasure.rs,
//! exec/ur_remeasure.rs) и шлёт MarketEvent::ExitGap. Здесь: замер ниже модели больше чем на guard.exit_gap_pct % —
//! монета закрывается для НОВЫХ входов тем же механизмом ручного чёрного списка (coin.blocked = да, coin.blocked_note =
//! «Авто (решение 248): …»), налог по замеру — в coin.exit_tax_seen_pct, журнал core.exit_gap и уведомление
//! coin.exit_gap. Идущие сделки не трогаются (их продажа — выход из позиции, чёрный список её не держит).
//! Решение 609: налог отличается от движения цены. Проба пере-замера сама даёт налог этой продажи на том же блоке
//! (ExitGap.tax, venues/bsc_dex/exec/exit_tax.rs): не больше модельного в пределах guard.exit_gap_pct (matches) — цена
//! ушла, монета не закрывается, запись «движение цены»; больше — закрывается с заметкой «Авто (решение 609)», налог —
//! измеренный или «по зачислению» (недостача зачисления при известной комиссии вывода; комиссия пришла
//! после продажи — core/exit_gap_late.rs). Налог не измерен — прежнее 248 с пометкой «налог не измерен».
//! Снятие (core/exit_gap_open.rs): свежая проверка налогов монеты (CoinCheck — в том числе внеочередная перепроверка, решение 247 п. Б)
//! дала налог продажи, при котором модельный выход сходится с замером в пределах guard.exit_gap_pct, — отметка,
//! заметка и налог по замеру снимаются сами (журнал и уведомление); или человек снимает отметку на экране «Монеты».
//! Уже в ручном списке (человек или другое авто-правило) — отметка и заметка не меняются, только журнал и уведомление.
//! Решение 355: закрытие монеты — отметкой ядра сразу в памяти настроек (core/coin_mark.rs), в базу — фоном.
//! Кто вызывает: core/tick_slow.rs (Touched::ExitGap), core/exit_gap_late.rs; gap_pct — venues/bsc_dex/exec/exit_gap.rs.
//! От чего зависит: blacklist.rs (ручная отметка, область монеты), engine.rs, deps.rs, settings.
//! Настройки: guard.exit_gap_pct (вся система, необязательная; не задана — авто-закрытия нет, запись в журнал);
//! пишет coin.blocked, coin.blocked_note, coin.exit_tax_seen_pct (по монете — по адресу, решение 211).

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::ExitGap;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::Core;

/// Кто меняет настройку (журнал изменений настроек).
pub(super) const AUTHOR: &str = "ядро: реальный выход продажи ниже модели (решение 248)";
/// Начало заметки авто-закрытия — по нему снимается только своя отметка (не ручная и не другого правила).
pub const NOTE_HEAD: &str = "Авто (решение 248)";
/// То же, когда налог измерен по событиям пробы (решение 609).
pub const NOTE_TAX: &str = "Авто (решение 609)";
/// Код уведомления (notify/catalog.rs).
pub(super) const CODE: &str = "coin.exit_gap";

/// Насколько замер ниже модели, % от модели. None — модель не больше нуля. Ошибок нет.
pub fn gap_pct(model: Decimal, real: Decimal) -> Option<Decimal> {
    (model > Decimal::ZERO).then(|| (model - real) / model * Decimal::ONE_HUNDRED)
}

/// Налог продажи по замеру, %: 100 − (100 − t) × замер / модель — НИЖНЯЯ граница налога в сети (выход пула вогнут
/// по входу: меньший вход даёт не меньше пропорционального выхода, — так же, как exec/executor/remeasure.rs seen_out).
/// Замер не ниже модели — налог модели. Принимает: модель, замер (USDT), модельный налог %. Ошибок нет.
pub fn seen_tax_pct(model: Decimal, real: Decimal, t: Decimal) -> Decimal {
    let h = Decimal::ONE_HUNDRED;
    if model <= Decimal::ZERO || real >= model {
        return t;
    }
    h - (h - t) * real / model
}

/// Сходится ли налог новой проверки с замером: модельный выход при налоге `t_new` (пропорционально входу) выше
/// замера не больше чем на `max` % — 1 − (100 − X) / (100 − t_new) ≤ max / 100. Принимает: налог по замеру X, новый
/// налог продажи, допуск %. Налог ≥ 100 % — сходится (выхода нет ни по модели, ни по замеру). Ошибок нет.
pub fn matches(seen: Decimal, t_new: Decimal, max: Decimal) -> bool {
    let h = Decimal::ONE_HUNDRED;
    if t_new >= h {
        return true;
    }
    Decimal::ONE - (h - seen) / (h - t_new) <= max / h
}

/// Замер выхода продажи: ниже модели больше guard.exit_gap_pct — монета закрыта для входа. Ошибок нет (сбой записи —
/// текст в журнал и уведомление: «внесите вручную»).
pub async fn on_gap(core: &Core, g: ExitGap) {
    // Решение 609: фактическая комиссия вывода уже известна — налог по зачислению; нет — замер ждёт её.
    let g = super::exit_gap_late::meet(g);
    let deps = &core.inner.deps;
    let venue = g.venue.0.clone();
    let r6 = |d: Decimal| d.round_dp(6).normalize();
    let Some(gap) = gap_pct(g.model_usdt, g.real_usdt) else {
        return;
    };
    // Решение 609: измеренный налог — из событий пробы; иначе нижняя граница по разрыву выхода (248).
    let (seen, model_tax, head) = match &g.tax {
        Some(t) => (t.real_pct, t.model_pct, NOTE_TAX),
        None => {
            let t = g.model_tax_pct;
            (seen_tax_pct(g.model_usdt, g.real_usdt, t), t, NOTE_HEAD)
        }
    };
    let r4 = |d: Decimal| d.round_dp(4).normalize();
    let (seen, model_tax) = (r4(seen), r4(model_tax));
    let how = match &g.tax {
        Some(t) if t.by_credit => format!("по зачислению {seen}%"),
        Some(_) => format!("измерен {seen}%"),
        None => format!("по замеру ~{seen}%, налог не измерен"),
    };
    // Аудит Base/Ethereum: выход продажи — в монете площадки DEX (venue.quote_asset; у base_dex — USDC).
    let unit = super::quote_unit::of(core, &g.venue);
    let what = format!(
        "{} {}: реальный выход продажи {} {unit}, модель {} {unit} (ниже на {}%; налог в модели {model_tax}%, {how})",
        g.deal_id,
        g.asset.ticker,
        r6(g.real_usdt),
        r6(g.model_usdt),
        r4(gap)
    );
    let s = &deps.settings;
    let max = match s.decimal("guard.exit_gap_pct", At::default()) {
        Ok(m) => m,
        Err(e) => {
            let text = format!("{what} — монета не закрыта для входа: {}", e.message);
            deps.log(Level::Info, "core.exit_gap", Some(&venue), &text, None)
                .await;
            return;
        }
    };
    if gap <= max {
        let text = format!("{what} — в пределах допуска guard.exit_gap_pct {max}%");
        deps.log(Level::Info, "core.exit_gap", Some(&venue), &text, None)
            .await;
        return;
    }
    if g.tax.is_some() && matches(seen, model_tax, max) {
        let text = format!(
            "{what} — движение цены: модель {} {unit}, получено {} {unit}; налог не выше модельного больше допуска guard.exit_gap_pct {max}%, вход не закрыт (решение 609)",
            r6(g.model_usdt),
            r6(g.real_usdt)
        );
        deps.log(Level::Info, "core.exit_gap", Some(&venue), &text, None)
            .await;
        return;
    }
    if let Some(note) = super::blacklist::manual(s, &g.asset, &[]) {
        let text = format!(
            "{what} — монета уже в ручном чёрном списке ({}), отметка не менялась",
            note.unwrap_or_default()
        );
        deps.log(Level::Warn, "core.exit_gap", Some(&venue), &text, None)
            .await;
        deps.notify(CODE, Some(&venue), &text).await;
        return;
    }
    let note = format!(
        "{head}: монета закрыта для входа: реальный выход продажи ниже модели (налог в модели {model_tax}%, {how}) — {what}, допуск guard.exit_gap_pct {max}%. Снимется само, когда перепроверка налогов даст налог продажи, сходящийся с замером, или снимите отметку на «Монетах»"
    );
    // Решение 355 (ревью t158 Б1): закрытие действует сразу — в памяти настроек (новый вход по монете уже видит
    // отметку); в базу — своей задачей хранилища.
    let scope = super::blacklist::coin_scope(&g.asset);
    let seen_v = Value::String(seen.to_string());
    let set = s
        .mark_now("coin.exit_tax_seen_pct", scope, |_| Some(seen_v), AUTHOR)
        .and_then(|_| super::coin_mark::block_now(s, &g.asset, &note, AUTHOR));
    let text = match set {
        Ok(()) => format!("{}: {note}", g.asset.ticker),
        Err(e) => format!(
            "{}: {note}; закрыть не удалось ({e}) — внесите вручную",
            g.asset.ticker
        ),
    };
    deps.log(Level::Warn, "core.exit_gap", Some(&venue), &text, None)
        .await;
    deps.notify(CODE, Some(&venue), &text).await;
}
