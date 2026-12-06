//! Файл: core/manual_gas.rs
//! Что делает: решение 497 (M1, spec-Q §2.17; Р13.12, Р16.1, Р17.2, Р18.1) — ручная продажа человека («Продать сейчас»,
//! «Продать и перегнать» по алерту и остановленной сделке) при цене газа выше потолка send.exit_gas_cap_gwei:
//! 1. До запуска продажи — проба (котировка продажи сделки на текущем месте, площадка DEX) в ручной области
//!    (gateway/exit_scope.rs manual_scope): адаптер записал (потолок, нужная цена) — команда не выполняется, итог
//!    «нужно подтверждение газа» (поля: потолок и нужная цена в gwei, газ пробы в USDT по потолку и по нужной цене);
//!    исходная команда запоминается по сделке (для [Да] и окна интерфейса); сделка остаётся в прежнем меню.
//! 2. [Да] первого вопроса — ManualAction::GasConfirm{deal, nonce: None}: та же команда в области подтверждения
//!    (uncapped_scope; действует на все отправки команды, пока не «Нет» — адаптер: uncapped_handle, Watch.manual) — без вопроса.
//!    [Нет] — GasConfirmNo{deal, None}: запомненная команда снимается, «Не продано: потолок газа сохранён.».
//! 3. Повторный вопрос (продажа не вошла за срок) и ответы на него — GasConfirm/GasConfirmNo{deal, Some(nonce)} →
//!    контракт шлюза Venue::manual_gas(nonce, yes) (адаптер DEX: трекер ждёт знак, venues/bsc_dex/send/track_manual.rs).
//!
//! Потолок не задан — вопроса нет. Автоматика вопроса не задаёт (признак ставит только эта команда).
//! Кто вызывает: core/commands.rs (precheck — до sell-команд; command — GasConfirm/GasConfirmNo).
//! От чего зависит: trade_ops.rs (sell_quote_of), gateway/exit_scope.rs, convert.rs (цена монеты газа), gas_ticker.rs.
//! Настройки: свои — нет (потолок читает адаптер).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use rust_decimal::Decimal;

use crate::core::types::{CostKind, DexAccountId, ManualAction, VenueId};
use crate::gateway::contract::VenueKind;

use super::engine::{Core, lk, rd};

/// Вопрос «Продать?» первого нажатия: числа и исходная команда.
#[derive(Debug, Clone, serde::Serialize)]
pub struct GasNeed {
    pub deal: String,
    pub cap_gwei: Decimal,
    pub need_gwei: Decimal,
    /// Газ пробы по потолку и по нужной цене, USDT (None — цена монеты газа не получена).
    pub cap_usdt: Option<Decimal>,
    pub need_usdt: Option<Decimal>,
    #[serde(skip)]
    pub action: ManualAction,
}

/// Ждущие ответа первые вопросы по сделке.
static ASKED: LazyLock<Mutex<HashMap<String, GasNeed>>> = LazyLock::new(Default::default);
/// USDT газа пробы на 1 gwei по сделке (из первого вопроса) — для пересчёта повторного вопроса.
static RATIO: LazyLock<Mutex<HashMap<String, Decimal>>> = LazyLock::new(Default::default);
/// Последний повторный вопрос кошелька (площадка, кошелёк) → (сделка, nonce, нужная цена wei) — без дублей.
type Reasks = HashMap<(String, String), (String, u64, alloy_primitives::U256)>;
static REASK: LazyLock<Mutex<Reasks>> = LazyLock::new(Default::default);

/// Начало текста итога «нужно подтверждение газа» (по нему Telegram и интерфейс узнают вопрос).
pub const NEED: &str = "Нужно подтверждение газа";

/// Ждущий первый вопрос сделки (Telegram, окно интерфейса). Ошибок нет.
pub fn asked(deal: &str) -> Option<GasNeed> {
    ASKED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(deal)
        .cloned()
}

/// Все ждущие первые вопросы (окно интерфейса «Ручное управление»). Ошибок нет.
pub fn all() -> Vec<GasNeed> {
    ASKED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
        .cloned()
        .collect()
}

/// Ждущие повторные вопросы: (сделка, nonce, нужная цена gwei) — окно интерфейса. Ошибок нет.
pub fn reasks() -> Vec<(String, u64, Decimal)> {
    REASK
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
        .map(|(d, n, w)| {
            (
                d.clone(),
                *n,
                crate::core::types::send_stall::wei_to_gwei(*w).unwrap_or_default(),
            )
        })
        .collect()
}

/// wei → gwei. Ошибок нет.
fn gwei(w: u128) -> Decimal {
    Decimal::from_i128_with_scale(i128::try_from(w).unwrap_or(i128::MAX), 9).normalize()
}

/// Сделка ручной продажи из команды: (id сделки, сделка). None — не ручная продажа или сделки нет. Ошибок нет.
fn deal_of(core: &Core, a: &ManualAction) -> Option<super::deal::Deal> {
    match a {
        ManualAction::SellNow { alert_id } | ManualAction::SellNowReturn { alert_id } => {
            lk(&core.inner.alerts).get(alert_id).map(|(_, d)| d.clone())
        }
        ManualAction::SellHalted { deal_id } | ManualAction::SellHaltedReturn { deal_id } => {
            lk(&core.inner.deals).get(deal_id).cloned()
        }
        // Доделка шага 10: запрос цены — сделка записи (алерт или остановленная сделка).
        ManualAction::QuotedSale { record, .. } => super::sale_price::record_deal(core, record),
        _ => None,
    }
}

/// Id сделки ручной продажи из команды (Telegram: к какому вопросу относится итог). Ошибок нет.
pub fn deal_of_action(core: &Core, a: &ManualAction) -> Option<String> {
    deal_of(core, a).map(|d| d.id)
}

/// Что делает: проба газа перед ручной продажей (см. шапку, п. 1). Принимает: ядро, команду. Возвращает: None —
/// продавать (вопроса нет, не ручная продажа, монета не на DEX, подтверждение уже дано); Some(Err(итог «нужно
/// подтверждение газа: …»)). Сбой пробы — None: продажа идёт как раньше и сама скажет причину. Ошибок нет.
pub async fn precheck(core: &Core, a: &ManualAction) -> Option<Result<String, String>> {
    if crate::gateway::exit_scope::uncapped_pending() {
        return None;
    }
    let d = deal_of(core, a)?;
    let acc: Option<DexAccountId> = super::dex_account::of_deal(core, &d.id).ok().flatten();
    probe(core, (&d.at, acc.as_ref()), d.held_asset(), d.qty, &d.id, a).await
}

/// Что делает: проба газа продажи на площадке `at` (только DEX; биржа — вопроса нет). Доделка шага 10: тем же
/// правилом — QuotedSale (core/sale_price.rs, площадка продажи из запроса цены). Принимает: ядро, (площадка, кошелёк),
/// монету, количество, id сделки, исходную команду. Возвращает: как precheck. Ошибок нет.
pub async fn probe(
    core: &Core,
    (at, acc): (&VenueId, Option<&DexAccountId>),
    asset: &crate::core::types::Asset,
    qty: Decimal,
    deal: &str,
    a: &ManualAction,
) -> Option<Result<String, String>> {
    if crate::gateway::exit_scope::uncapped_pending() {
        return None;
    }
    let dex = rd(&core.inner.kinds)
        .iter()
        .any(|(v, k)| v == at && *k == VenueKind::Dex);
    if !dex {
        return None;
    }
    let d = (at.clone(), deal.to_string());
    let probe = super::trade_ops::sell_quote_of(core, acc, at, asset, qty, Some(deal));
    let (res, over) = crate::gateway::exit_scope::manual_scope(probe).await;
    let (cap, need) = over?;
    let gas_coin: Option<Decimal> = res.ok().map(|(_, (_, q, _))| {
        q.costs
            .iter()
            .filter(|c| matches!(c.kind, CostKind::Gas | CostKind::ApproveGas))
            .map(|c| c.amount)
            .sum()
    });
    let price = match (&gas_coin, super::gas_ticker::for_venue(core, &d.0)) {
        (Some(g), Ok(t)) => {
            let cex: Vec<VenueId> = rd(&core.inner.kinds)
                .iter()
                .filter(|(_, k)| *k == VenueKind::Cex)
                .map(|(v, _)| v.clone())
                .collect();
            super::convert::price_of(&core.inner.deps, &cex, &t, *g)
                .await
                .ok()
        }
        _ => None,
    };
    let (cg, ng) = (gwei(cap), gwei(need));
    let need_usdt = gas_coin.zip(price).map(|(g, p)| (g * p).round_dp(4));
    let cap_usdt = need_usdt
        .filter(|_| !ng.is_zero())
        .map(|n| (n * cg / ng).round_dp(4));
    let g = GasNeed {
        deal: d.1.clone(),
        cap_gwei: cg,
        need_gwei: ng,
        cap_usdt,
        need_usdt,
        action: a.clone(),
    };
    ASKED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(d.1.clone(), g);
    let usd = |x: Option<Decimal>| x.map_or_else(String::new, |v| format!(" (≈{v} USDT)"));
    Some(Err(format!(
        "{NEED}: сделка {} — потолок газа {cg} gwei{}, сейчас для продажи нужно {ng} gwei{}. Продать?",
        d.1,
        usd(cap_usdt),
        usd(need_usdt)
    )))
}

/// Ответы «Продать?»: GasConfirm / GasConfirmNo. Принимает: ядро, команду, кто. Возвращает: None — не отсюда.
pub async fn command(core: &Core, a: &ManualAction, who: &str) -> Option<Result<String, String>> {
    let (deal, nonce, yes) = match a {
        ManualAction::GasConfirm { deal, nonce } => (deal, *nonce, true),
        ManualAction::GasConfirmNo { deal, nonce } => (deal, *nonce, false),
        _ => return None,
    };
    Some(match nonce {
        None => first(core, deal, yes, who).await,
        Some(n) => again(core, deal, n, yes).await,
    })
}

/// Ответ на первый вопрос. Ошибки: вопроса уже нет.
async fn first(core: &Core, deal: &str, yes: bool, who: &str) -> Result<String, String> {
    let g = ASKED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(deal)
        .ok_or("Уже разрешилось: вопроса о газе нет")?;
    if !yes {
        return Ok("Не продано: потолок газа сохранён.".into());
    }
    if let Some(n) = g.need_usdt.filter(|_| !g.need_gwei.is_zero()) {
        RATIO
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(deal.to_string(), n / g.need_gwei);
    }
    let cmd = crate::core::types::ManualCommand {
        action: g.action,
        source: crate::core::types::CommandSource::Ui,
        by: Some(format!("{who} (подтвердил газ {} gwei)", g.need_gwei)),
        at: chrono::Utc::now(),
    };
    Box::pin(crate::gateway::exit_scope::uncapped_scope(
        core.run_command(&cmd),
    ))
    .await
}

/// Ответ на повторный вопрос (трекер держит nonce): контракт шлюза manual_gas. Ошибки: текст причины.
async fn again(core: &Core, deal: &str, nonce: u64, yes: bool) -> Result<String, String> {
    let d = lk(&core.inner.deals)
        .get(deal)
        .cloned()
        .ok_or_else(|| format!("Уже разрешилось: сделки {deal} нет"))?;
    let acc = super::dex_account::of_deal(core, deal)?;
    let gw = core
        .inner
        .deps
        .gw
        .get_as(&d.at, acc.as_ref())
        .await
        .map_err(|e| e.message)?;
    gw.manual_gas(nonce, yes).await.map_err(|e| e.message)
}

/// Чем разрешилось — словами для закрытого вопроса. Ошибок нет.
fn resolved_how(r: &crate::core::types::Resolved) -> &'static str {
    use crate::core::types::ResolvedBy as B;
    match r.by {
        B::Original => "вошла продажа",
        B::Replace => "вошло замещение продажи",
        B::Cancel => "вошла отмена — продажа не исполнена",
        B::Foreign => "nonce занят другой транзакцией",
        B::Manual => "очередь снята вручную",
    }
}

/// Что делает: повторный вопрос «Продать?» по событию очереди (stall.ask появился или сменилась цена) — уведомление
/// manual.gas_reask с кнопками [Да] / [Нет] (e:gc.<сделка>.<nonce>.<y|n>, без срока — Р18.1); вопрос снят — память
/// очищается. USDT — по газу пробы первого вопроса (RATIO) × нужная цена; нет — без USDT. Принимает: ядро, событие,
/// имя кошелька. Ошибок нет.
pub async fn on_queue(core: &Core, q: &crate::core::types::WalletQueue, name: &str) {
    let key = (
        q.venue.0.clone(),
        q.account.as_ref().map(|a| a.0.clone()).unwrap_or_default(),
    );
    let ask = q.stall.as_ref().and_then(|s| s.ask.clone());
    let Some(a) = ask else {
        if q.stall.is_some()
            || q.resolved.is_some()
            || matches!(q.state, crate::core::types::WalletQueueState::Free)
        {
            let gone = REASK.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
            // Доделка шага 10: вопрос закрыт — все его сообщения правятся на итог, кнопки снимаются.
            if let Some((deal, nonce, _)) = gone {
                let how = match &q.resolved {
                    Some(r) => format!("Уже разрешилось: {}", resolved_how(r)),
                    None => "Ответ принят — вопрос закрыт".to_string(),
                };
                core.inner
                    .deps
                    .notifier
                    .close_gas(
                        &deal,
                        nonce,
                        &format!("Вопрос «Продать?» сделки {deal} (nonce {nonce}): {how}"),
                    )
                    .await;
            }
        }
        return;
    };
    let now = (a.deal.clone(), a.nonce, a.need_wei);
    if REASK
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key, now.clone())
        == Some(now)
    {
        return;
    }
    let need_gwei = crate::core::types::send_stall::wei_to_gwei(a.need_wei).unwrap_or_default();
    let usdt = RATIO
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&a.deal)
        .map(|r| (r * need_gwei).round_dp(4));
    let op = q.stall.as_ref().map(|s| s.op.clone()).unwrap_or_default();
    let text = format!(
        "🔴 Продажа не входит — кошелёк {name}\n🔴 {op} (сделка {}, nonce {}): сейчас для продажи нужно {} gwei{}. Продать?\n\
         Пока вы решаете, отмены и предел ожидания не действуют.",
        a.deal,
        a.nonce,
        need_gwei.round_dp(2),
        usdt.map_or_else(String::new, |u| format!(" (≈{u} USDT)"))
    );
    let acts = vec![
        crate::notify::acts::act("Да, продать", format!("e:gc.{}.{}.y", a.deal, a.nonce)),
        crate::notify::acts::act("Нет", format!("e:gc.{}.{}.n", a.deal, a.nonce)),
    ];
    let tag = crate::notify::routes::Tag::Plain;
    core.inner
        .deps
        .notify_tagged_acts("manual.gas_reask", Some(&q.venue.0), &text, tag, acts)
        .await;
}
