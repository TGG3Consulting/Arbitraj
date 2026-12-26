//! Файл: venues/bsc_dex/check/taxes.rs
//! Что делает: проверка налогов одной монеты (решение 30): пробный обмен в каждом её пуле, где проба проходит — глубоком
//! в оба направления или мелком, где пробный круг проходит по расчёту пула (решение 393, check/taxes_util.rs probe_pools;
//! V2 впереди: только они поддерживают монеты с налогом); газ обмена, разрешений и налоги монеты В ЭТОМ пуле (решение 146: налог зависит от
//! пула) — по каждому пулу в PoolFacts; налоги монеты для ядра — наименьшие по пулам (check/pool_taxes.rs).
//! Источник встречного токена для пробы — другой пул V2/V3 реестра с наибольшим его балансом (проверяемый пул не
//! трогается). Пул с промежуточной монетой (решение 52): сумма пробы check.probe_usdt пересчитывается в неё
//! (quote/rate.rs) — так налог монеты меряется и на этом шаге.
//! Итог — CoinCheck: налоги известны, или «проверка не прошла» с причиной (чёрный список у ядра) — только если пробный
//! обмен действительно выполнен и откатился (покупка — в каждом пуле; или покупка где-то прошла, но продажа откатилась
//! в каждом пуле без помех — решение 146). Нет достоверного пула, нет источника пробы, сбой узла, не задана
//! настройка — «не проверено» (NotChecked): это не свойство монеты, чёрного списка нет (Outcome::Wait / Config).
//! Кто вызывает: check/cycle.rs.
//! От чего зависит: check/probe.rs, check/pool_taxes.rs, check/native_probe.rs (нативная BNB, решение 62), quote/rate.rs, check/state.rs, pools/registry.rs, tokens.rs, num.rs, wallet/signer.rs, node/call.rs.
//! Настройки: check.probe_usdt [bsc_dex] (сумма пробы); через probe.rs — адреса Universal Router, Permit2, квотера,
//! exec.executor_address (пул вида без своего пути — проба через исполнитель, check/probe_exec.rs).
//!
//! Налог, % = (ожидалось − пришло) / ожидалось · 100 — research/flow/bsc_dex.md, раздел 6 (модель налога у
//! Uniswap SDK: buyFeeBps/sellFeeBps — доля, удерживаемая при переводе).

use alloy_primitives::Address;
use chrono::{DateTime, Utc};

use crate::core::types::{Asset, CheckState, CoinCheck, TokenTaxes};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::heads::Heads;
use super::super::num;
use super::super::pools::registry::Registry;
use super::super::tokens::Tokens;
use super::super::wallet::signer;
use super::pool_taxes;
use super::state::Checks;
use super::taxes_util::Sources;

/// Имя источника проверки в CoinCheck.source (решение 30: источники подключаемые).
pub const SOURCE: &str = "eth_simulateV1";

/// Итог проверки монеты.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Налоги измерены.
    Known(TokenTaxes),
    OneShare(TokenTaxes),
    /// Пробный обмен выполнен и откатился (или выход 0) — проверка не прошла: чёрный список у ядра.
    Failed(String),
    /// Проверить пока нельзя: нет достоверного пула, нет источника пробы, узел не ответил — «не проверено»,
    /// повтор, как только у монеты появится достоверный пул (pools/progress.rs).
    Wait(String),
    /// Ревью t178 (Б1): хоть один пул дал ВЕРДИКТ (пробная покупка или продажа откатилась при обычном ответе квотера), а
    /// итога монеты нет из-за помех на других пулах — «не проверено», и прежний итог «прошла» НЕ держится (ловушку,
    /// включённую у известной монеты, помеха на другом пуле не прячет): NotChecked до чистого прохода; прежний «не
    /// прошла» остаётся. Повтор — как у Wait.
    Doubt(String),
    /// Не задана настройка (dex.quoter, ключ кошелька…) — «не проверено»; второе — имена этих настроек (GatewayError.setting):
    /// перепроверка при задании именно их (решение 75).
    Config(String, Vec<String>),
}

/// Проверяет монету и пишет газ пулов в checks. Принимает: тикер, адрес монеты, USDT, головы сети (свежее время блока
/// для срока транзакции пробы берётся прямо перед каждой симуляцией — probe.rs), первая ли это проверка монеты
/// (решение 583, Б6: только в ней пул с годным Disk-фактом не пробуется).
/// Возвращает: CoinCheck (Known / Failed; ждёт пула или настройки — NotChecked) и итог. Ошибок нет.
#[allow(clippy::too_many_arguments)]
pub async fn check_coin(
    ctx: &Ctx,
    reg: &Registry,
    checks: &Checks,
    tokens: &Tokens,
    sources: &Sources,
    ticker: &str,
    coin: Address,
    usdt: Address,
    heads: &Heads,
    first: bool,
) -> (CoinCheck, Outcome) {
    // Решение 583 (A): checked_at — самое старое время взятых Disk-фактов (не позже «сейчас»).
    let mut at = Utc::now();
    let out = match run(ctx, reg, checks, tokens, sources, coin, usdt, heads, first).await {
        Ok((o, oldest)) => {
            at = oldest.map_or(at, |d| d.min(at));
            o
        }
        // Решение 449 (общее правило): закрытые секреты (ключ кошелька проб, ключ узла) — имя ожидания
        // secrets_wait::KEY: монета перепроверяется сразу при разблокировке (tax_cycle.rs), а не через
        // tax.recheck_interval_s (раньше имени не было — due_config её не брал).
        Err(e) if matches!(e.code, ErrorCode::NotConfigured | ErrorCode::SecretsLocked) => {
            let wait = super::super::secrets_wait::waits(&e);
            Outcome::Config(e.message, wait.into_iter().collect())
        }
        Err(e) => Outcome::Wait(e.message),
    };
    let (taxes, checked_at) = match &out {
        Outcome::Known(t) => (CheckState::Known(t.clone()), Some(at)),
        Outcome::OneShare(t) => (CheckState::OneShare(t.clone()), Some(at)),
        Outcome::Failed(reason) => (
            CheckState::Failed {
                reason: reason.clone(),
            },
            Some(at),
        ),
        Outcome::Wait(_) | Outcome::Doubt(_) | Outcome::Config(..) => {
            (CheckState::NotChecked, None)
        }
    };
    let check = CoinCheck {
        venue: ctx.venue(),
        asset: Asset {
            chain: super::asset_chain::of(ctx),
            ticker: ticker.to_string(),
            contract: Some(coin),
        },
        taxes,
        source: SOURCE.to_string(),
        checked_at,
        wait: match &out {
            Outcome::Wait(w) => Some(w.clone()),
            Outcome::Doubt(w) => Some(format!(
                "проба дала вердикт по пулу, итога нет из-за помех на других пулах: {w}"
            )),
            Outcome::Config(w, _) => Some(format!("не задана настройка: {w}")),
            _ => None,
        },
    };
    (check, out)
}

/// Пробы по пулам монеты. Возвращает: итог (см. Outcome). Ошибки: настройки, ключ, узел — вызывающий делает из них
/// Config / Wait.
#[allow(clippy::too_many_arguments)]
async fn run(
    ctx: &Ctx,
    reg: &Registry,
    checks: &Checks,
    tokens: &Tokens,
    sources: &Sources,
    coin: Address,
    usdt: Address,
    heads: &Heads,
    first: bool,
) -> GatewayResult<(Outcome, Option<DateTime<Utc>>)> {
    let wallet = signer::address(ctx)?;
    let usdt_dec = tokens.decimals(ctx, usdt).await?;
    // Аудит settle-node п. 10: в тексте — расчётная монета площадки (venue.quote_asset), а не «USDT».
    let probe = num::to_units(ctx.dec("check.probe_usdt")?, usdt_dec).ok_or_else(|| {
        let quote = ctx
            .text("venue.quote_asset")
            .unwrap_or_else(|_| "расчётной монеты".into());
        ctx.not_set(
            "check.probe_usdt",
            format!("check.probe_usdt не переводится в единицы {quote}"),
        )
    })?;
    let want = checks.want();
    let (mut pools, env, shallow) =
        super::taxes_util::probe_pools_with(ctx, reg, tokens, &coin, usdt_dec, &|r| want.edge(r))?;
    // Решение 583 (B): пулы монеты — (ярус приоритета, V2 → V3 → V4 прежним порядком, ссылка) — check/probe_want.rs.
    super::probe_want::sort_pools(want, &mut pools);
    if pools.is_empty() {
        // Пробовать нечем: причины по каждому пулу — глубина не считается, мелкий (с цифрами), спит (решение 73).
        let mut why = env;
        if why.is_empty() {
            why.push(super::tax_deep::SHALLOW.into());
        }
        why.extend(shallow);
        return Ok((Outcome::Wait(why.join("; ")), None));
    }
    // Решение 146: налоги каждого пула с удачной пробой и прочие входы вердикта (facts_use.rs Acc; проба пула —
    // check/taxes_one.rs). Решение 583 (A): пул с годным Disk-фактом при ПЕРВОЙ проверке монеты не пробуется (Б6), его
    // входы — после свежих проб (facts_record.rs settle: свежий откат или налог выше — Disk снят, пул пробуется сейчас, Б1).
    let one = super::taxes_one::One { ctx, reg, checks, tokens, sources, coin, usdt, heads, wallet, probe, usdt_dec };
    let mut acc = super::facts_use::Acc { env, ..Default::default() };
    let mut used = Vec::new();
    for (i, (e, fit)) in pools.iter().enumerate() {
        let r = &e.pool.reference;
        match super::facts_use::skip(&checks.pool_arc(r), checks.facts(), r, first) {
            Some(f) => used.push((i, f)),
            None => {
                let was = super::probe_note::mark(&acc);
                one.run(e, fit, &mut acc).await?;
                super::probe_note::write(ctx, r, &acc, &was); // причина пула — на экран «Монеты» (решение 687)
            }
        }
    }
    let oldest = super::facts_record::settle(&one, &pools, used, &mut acc).await?;
    if pool_taxes::coin(&acc.measured).is_none()
        && let Some(t) = pool_taxes::coin(&acc.single)
    {
        return Ok((Outcome::OneShare(t), oldest));
    }
    let others = (acc.failed, acc.env, acc.config);
    let out = pool_taxes::outcome(&acc.measured, acc.zero, &acc.misses, others, &acc.unmeasured);
    Ok((out, oldest))
}
