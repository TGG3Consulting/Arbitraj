//! Файл: venues/bsc_dex/exec/presell.rs
//! Что делает: симуляция продажи DEX ДО покупки (решение 234; живой случай ASS 08.11, сделки 20261108113609086ASS и
//! 20261108175020857ASS: план с налогом продажи 3.166 %, каждая продажа через исполнитель откатывалась «minOut»
//! contracts/ArbExecutor.sol — монету купили на MEXC и вывели, продать не смогли). Продажа собирается ТЕМ ЖЕ путём, что
//! настоящая (exec/dry_build.rs в режиме AsTrade — те же функции и порядок, что exec/trade.rs: прямой, умный, бандл,
//! исполнитель при exec.executor_address), кошельком вида на счёт сделки (Ctx::bound — маппинг), на количество запроса
//! (ожидаемый приход после вывода и налога перевода), с тем же минимумом выхода (exec/leg_min.rs от req.worst_price),
//! и прогоняется одной eth_simulateV1 (exec/dry_sim.rs). Монет у кошелька ещё нет: тот же приём, что у сухой сделки и
//! пробы налогов, — первым вызовом той же симуляции перевод монет на кошелёк от пула-источника ВНЕ маршрута
//! (exec/dry_fund.rs; пул маршрута не трогается, его резервы те же, что увидит продажа). Выход = баланс USDT кошелька
//! после − до, т. е. после реального налога токена на реальной сумме реальным кошельком, минус излишек пары, который
//! создало само пополнение (решение 252, вариант «б», exec/dry_surplus_cut.rs; строка «излишек пары от пополнения: …»
//! — в «монеты в симуляции» журнала core.precheck и в причину отказа).
//! Нативная BNB (решение 62): продаётся value транзакции, в симуляции не пополняется — у кошелька меньше суммы —
//! NotApplicable с причиной (у нативной монеты нет контракта, налога токена нет).
//! Решение 303 (t134): план продажи прямого и умного пути собран с разрешениями, которых не хватает СЕЙЧАС
//! (wallet/approve.rs lacking: сумма или истёкший срок Permit2) — строка журнала dex.presell_approve: перед продажей
//! уйдёт approve и обмен подождёт его блока. Решение 476 (Тигран 20.11): после покупки, пока монета в пути, они уходят
//! заранее (exec/preapprove.rs); симуляция до покупки по-прежнему ничего не отправляет.
//! Решение 380 (t166): пополнить на весь объём нечем (у кошелька до покупки монет нет, источников мало — живой бот
//! 17.11: 350 отказов AVA, FLOKI, NXT, YCT, MIRA) — не отказ, а PresellOutcome::Short с объёмом, который можно проверить
//! (доля объёма запроса: можно / нужно единиц входа); ядро пересчитывает сделку на него и зовёт симуляцию снова
//! (core/precheck_dex_cut.rs) — сделка идёт только на объёме, проверенном симуляцией целиком.
//! Решение 382 (выравнивание с 177): расхождение с квотером у продажи выхода — продажа собрана по квотеру, как настоящая
//! (exec/dry_checks.rs), строка — в DexPresell.by_quoter и в текст отказа.
//! Решение 407 (t192, живой бот 18.11, NXT mexc → bsc_dex: объём урезан 380 до 207.35 из 6981.38): при заданной
//! presell.balance_slot_scan баланс монеты кошелька в симуляции — подменой слота баланса (exec/presell_credit.rs,
//! presell_slot.rs), и проверяется продажа ПОЛНОГО объёма; слот не найден достоверно / подмена не дала ровно нужного —
//! путь как раньше (пополнение dry_fund, Short 380), причина — в «монеты в симуляции» и в тексте Short.
//! Кто вызывает: venue.rs (контракт dex_presell).
//! От чего зависит: exec/{dry_build, dry_sim (Io), dry_swap (io), presell_credit, trade (sides), native}.rs,
//! quote/{direct, pool_tax}.rs,
//! wallet/{signer, balances}.rs, num.rs.
//! Настройки: presell.balance_slot_scan (через presell_credit); через вызываемые — exec.dex_slippage_pct,
//! exec.executor_address, dex.*, smart.*, verify.*.

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::{DexPresell, PresellOutcome, PresellShort, Side, TradeRequest};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::journal::Level;

use super::super::num;
use super::super::quote::{Quoting, direct, pool_tax};
use super::super::wallet::{balances, signer};
use super::dry_build::{self, Built};
use super::dry_sim::Io;
use super::executor::dry::DryMode;
use super::{dry_fund_gather, dry_surplus_cut, dry_swap, native, presell_credit, trade};

/// Симуляция продажи. Принимает: котировку (вид на счёт сделки), запрос продажи как у исполнения (маршрут из плана).
/// Возвращает: PresellOutcome::Done(DexPresell); решение 380 — Short: пополнить кошелёк на весь объём нечем, с
/// объёмом, который можно проверить (exec/dry_fund_gather.rs qty_share). Ошибки: NotConfigured (кошелёк не выбран, настройки), NoRoute (нет маршрута, сборка,
/// откат симуляции — с минимумами и ожидаемым), QuoteMismatch (цена хуже худшей), StaleData, BadResponse (выход не
/// прочитан), NotApplicable (нативная BNB без суммы на кошельке), узел.
pub async fn run(q: &Quoting, req: TradeRequest) -> GatewayResult<PresellOutcome> {
    let ctx = &q.ctx;
    // Решение 132: только кошельком счёта сделки — кошелёк «пробы» здесь не годится.
    ctx.bound()?;
    if req.side != Side::Sell {
        return Err(ctx.err(ErrorCode::Internal, "симуляция до покупки — только продажа"));
    }
    let wallet = signer::address(ctx)?;
    let route = req
        .route
        .clone()
        .ok_or_else(|| ctx.err(ErrorCode::NoRoute, "в плане продажи нет маршрута DEX"))?;
    let ready = dry_build::build(q, &req, &route, wallet, DryMode::AsTrade).await?;
    // Решение 303: продаже сейчас не хватает разрешений (сумма или срок Permit2 истёк) — видно до покупки.
    if let Built::One(p) = &ready.built
        && !p.approvals.is_empty()
    {
        let msg = format!(
            "{} {}: продаже на DEX не хватает разрешений ({} шт.: сумма меньше продажи или срок Permit2 истёк) — \
             уйдёт заранее, пока монета в пути (решение 476), иначе — перед обменом с ожиданием его блока (решение 303)",
            req.deal_id,
            req.asset.ticker,
            p.approvals.len()
        );
        ctx.log(Level::Info, "dex.presell_approve", msg, None).await;
    }
    let (coin, usdt, decs) = trade::sides(q, &req).await?;
    let is_native = native::is_native(ctx, &req.asset);
    let bad = || {
        ctx.err(
            ErrorCode::BadResponse,
            "сумма симуляции не переводится в число",
        )
    };
    let dec = |v: U256| num::to_decimal(v, decs.1).ok_or_else(bad);
    let min_legs = ready
        .legs
        .iter()
        .filter_map(|l| l.last())
        .map(|s| dec(s.order.min_out))
        .collect::<GatewayResult<Vec<Decimal>>>()?;
    let min_sum: Decimal = min_legs.iter().copied().sum();
    // Нативная BNB уходит value транзакции — в симуляции не пополняется (как у сухой сделки).
    if let Built::One(p) = &ready.built
        && !p.value().is_zero()
    {
        let have = balances::bnb(ctx, wallet).await?;
        let need = num::to_decimal(p.value(), num::BNB_DECIMALS).ok_or_else(bad)?;
        if have < need {
            // Аудит 28.11.2026: подпись — тикер газа площадки (dex.gas_ticker), не зашитое «BNB».
            let unit = super::super::gas_ticker::label(ctx);
            let why = format!(
                "продажа {unit}: у кошелька {have} {unit}, нужно {need} — нативная монета в симуляции не пополняется \
                 (налога токена у неё нет)"
            );
            return Err(ctx.err(ErrorCode::NotApplicable, why));
        }
    }
    // Пополнение входа — с наибольшим налогом покупки среди пулов монеты (как сухая сделка, решение 146).
    let taxes = direct::taxes_at(q, &req.asset, Some(req.qty))
        .ok()
        .map(|mut t| {
            t.buy_pct = t.buy_pct.max(pool_tax::max_buy(q, &coin));
            t
        });
    let io = Io {
        taxes_in: taxes.as_ref(),
        ..dry_swap::io(&ready, Side::Sell, is_native, (coin, usdt))
    };
    // Решение 407: баланс входа подменой слота (exec/presell_credit.rs); не вышло — путь как раньше, с пометкой.
    let (sim, miss) = presell_credit::run(q, &ready, wallet, &io).await?;
    // Решение 252, вариант «б»: выход уже уменьшен на излишек пары от пополнения — строка в журнал и в причину отказа.
    // Аудит 28.11.2026: подпись — расчётная монета площадки (venue.quote_asset), не зашитое «USDT».
    let qa = ctx
        .text("venue.quote_asset")
        .unwrap_or_else(|_| "расчётная монета".into());
    let surplus = sim
        .surplus
        .map(|s| dry_surplus_cut::line(&s, decs.0, decs.1, &qa));
    let tail = || {
        format!(
            "кошелёк {wallet:#x}, форма {}, ожидалось {} {qa} (живой пересчёт, модельный налог), минимум {} {qa} \
             (по долям: {}), блок {}{}{}",
            ready.form,
            ready.usdt.round_dp(6),
            min_sum.round_dp(6),
            list(&min_legs),
            ready.at.number,
            surplus.as_ref().map_or(String::new(), |l| format!("; {l}")),
            ready
                .by_quoter
                .as_ref()
                .map_or(String::new(), |l| format!("; продажа по квотеру: {l}"))
        )
    };
    if let Some(why) = sim.reason {
        let why = format!("симуляция продажи до покупки не прошла: {why}; {}", tail());
        // Решение 380: причина — только нехватка источников пополнения: ядро пересчитает сделку на объём, который можно
        // проверить. Доля не считается (числа не переводятся) — как до решения: отказ.
        if let Some(fundable) = sim
            .fundable
            .and_then(|f| dry_fund_gather::qty_share(req.qty, f, io.need, decs.0))
        {
            let (no_credit, credit_why) = miss.map_or((None, String::new()), |(k, w)| (Some(k), w));
            return Ok(PresellOutcome::Short(PresellShort {
                need: req.qty,
                fundable,
                why,
                no_credit,
                credit_why,
            }));
        }
        return Err(ctx.err(ErrorCode::NoRoute, why));
    }
    let got = sim.out.ok_or_else(|| {
        let unit = super::super::place_label::quote(ctx);
        ctx.err(
            ErrorCode::BadResponse,
            format!("выход {unit} симуляции не прочитан"),
        )
    })?;
    let out = dec(got)?;
    if out < min_sum {
        let why = format!(
            "симуляция продажи до покупки: выход {} {} меньше минимума; {}",
            out.round_dp(6),
            super::super::place_label::quote(ctx),
            tail()
        );
        return Err(ctx.err(ErrorCode::NoRoute, why));
    }
    Ok(PresellOutcome::Done(Box::new(DexPresell {
        wallet: format!("{wallet:#x}"),
        form: ready.form.clone(),
        block: ready.at.number,
        coins: ready.coins,
        out,
        expected: ready.usdt,
        min_legs,
        funding: match (sim.funding, surplus) {
            (Some(f), Some(l)) => Some(format!("{f}; {l}")),
            (f, l) => f.or(l),
        },
        gas_swap: sim.gas_swap,
        // Решение 382: продажа собрана по квотеру, как настоящая продажа выхода (решение 177).
        by_quoter: ready.by_quoter.clone(),
    })))
}

/// «1.23; 4.56» — минимумы долей для текста. Ошибок нет.
fn list(v: &[Decimal]) -> String {
    v.iter()
        .map(|x| x.round_dp(6).normalize().to_string())
        .collect::<Vec<_>>()
        .join("; ")
}
