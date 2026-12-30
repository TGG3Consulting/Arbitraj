//! Файл: core/reconcile.rs
//! Что делает: сверка балансов (шаг 6 ТЗ) раз в ledger.reconcile_interval_s: балансы всех включённых
//! площадок через шлюз → экран «Балансы»; монеты, которые по учёту бота лежат на площадке (открытые
//! сделки не в пути), должны там быть — меньше — расхождение: новые сделки с этой площадкой останавливаются (пауза
//! площадки, решение 221) и уведомление risk.reconcile_mismatch. Плюс: мало BNB на газ у DEX (risk.low_bnb), мало USDT
//! (risk.low_usdt по порогу alert.min_usdt площадки — low_cash.rs, решение 54), возврат USDT «отдельно».
//! Решение 112 (reconcile_confirm.rs): учёт площадки снимается до и после запроса её балансов — монета, по которой
//! сделка за это время сдвинулась, в круге не сверяется; расхождение по монете ставит паузу и уведомляет, только если
//! держится ledger.reconcile_confirm_rounds кругов подряд.
//! Решение 118 (Я-11): балансы одной площадки не получены (подтверждено теми же кругами) — пауза этой площадки
//! (venue_paused), а не системы; с решения 221 и расхождение монет — тоже пауза площадки. Я-21: «вложено по монетам»
//! на «Балансах» — по «тикер (адрес коротко)».
//! Решение 132: у DEX сверяется каждый кошелёк отдельно (reconcile_holders.rs): свои балансы, учёт сделок кошелька,
//! «мало USDT» и «мало BNB»; на «Балансах» — строка «площадка «кошелёк»».
//! Решение 221 (reconcile_pause.rs, Тигран 08.11): подтверждённая проблема сверки (расхождение монет или «балансы не
//! получены») ставит паузу только ЭТОЙ площадке, системный режим не меняется; журнал
//! core.control; пауза снимается сама после ledger.reconcile_confirm_rounds чистых кругов подряд ЭТОЙ площадки, если
//! её не ставил и не снимал человек или другой модуль.
//! Решение 230 (reconcile_wallet.rs): у DEX проблема кошелька ставит паузу только ЭТОМУ кошельку (Risk.wallet_paused),
//! а не площадке; снимается сама по чистым кругам этого кошелька. Постановка паузы площадке или кошельку — отдельное
//! короткое сообщение risk.reconcile_paused (чат «Неудачные» и «Общий»).
//! Решение 413 (ревью t198): ждущие доли остановленные сделки биржи подтверждаются по балансу круга (credit_halted.rs).
//! Решение 770: у биржи со списком валют «мало денег» — по каждой валюте (low_cash.rs each); без списка — как раньше.
//! Кто вызывает: core/engine.rs (задача run).
//! От чего зависит: engine.rs, wait.rs, free_cash.rs, reconcile_pause.rs, reconcile_wallet.rs, cash_return.rs, precheck.rs (BNB), deal.rs,
//! reconcile/ledger_alarm.rs, cash_transfer/find.rs (решение 613), reconcile_confirm.rs, reconcile_key.rs (ключ монеты: биржа — тикер, DEX — адрес; решение 211, ревью В2).
//! Настройки: ledger.reconcile_interval_s, ledger.reconcile_confirm_rounds, alert.min_usdt (через low_cash.rs),
//! risk.min_bnb_balance, venue.quote_asset.

use std::collections::{HashMap, HashSet};

use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::Notify;

use crate::core::types::VenueId;
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::{Core, lk, rd};
use super::reconcile_confirm::{Streak, UNAVAILABLE, expected, stable};
use super::reconcile_wallet::CheckedWallets;
use super::view::CoreEvent;
use super::wait::{Pacer, Unit};

pub mod ledger_alarm;

/// Проблема круга: код события, площадка, текст; ключ «площадка/монета» — у расхождения по монете (оно ждёт
/// подтверждения кругами подряд), None — у остальных (сразу); кошелёк DEX (id) — у проблемы кошелька (решение 230:
/// пауза ставится кошельку, а не площадке), None — у биржи.
pub type Found = (
    &'static str,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
);

/// Задача сверки. Работает, пока жива система. Уведомление о каждой проблеме — один раз, пока она есть.
pub async fn run(core: Core) {
    let mut pacer = Pacer::new("ledger.reconcile_interval_s", Unit::Seconds, None);
    let quiet = Notify::new();
    let mut active: HashSet<String> = HashSet::new();
    let mut streak = Streak::default();
    let mut lift = super::reconcile_pause::Lift::default();
    // Решение 230: свой счёт чистых кругов у кошельков DEX на паузе.
    let mut lift_w = super::reconcile_pause::Lift::default();
    let ledger = ledger_alarm::Alarm::default();
    super::low_gas::serve(&core);
    loop {
        pacer.pause(&core.inner.deps, &quiet).await;
        ledger.check(&core);
        super::cash_transfer::find::round(&core);
        let (all, checked, wallets) = once(&core).await;
        // Решение 221: пауза площадки от сверки снимается сама после ledger.reconcile_confirm_rounds чистых кругов
        // подряд этой площадки; решение 230 — так же пауза кошелька DEX по его кругам.
        super::reconcile_pause::maybe_lift(&core, &mut lift, &checked, &all).await;
        super::reconcile_wallet::maybe_lift(&core, &mut lift_w, &wallets, &all).await;
        let keys: Vec<String> = all.iter().filter_map(|f| f.3.clone()).collect();
        let (confirmed, waiting) = streak.mark(&core, &keys);
        for (key, n, need) in waiting {
            let text = format!("Расхождение {key}: круг {n} из {need} — паузы пока нет, ждём подтверждения");
            core.inner.deps.log(Level::Info, "core.reconcile", None, text, None).await;
        }
        let found: Vec<Found> = all
            .into_iter()
            .filter(|f| f.3.as_ref().is_none_or(|k| confirmed.contains(k)))
            .collect();
        // Решения 118 (Я-11) и 221: расхождение или «балансы не получены» — пауза только этой площадки, с записью в
        // журнал и автоснятием (reconcile_pause.rs); решение 230: у DEX — пауза только этого кошелька
        // (reconcile_wallet.rs).
        super::reconcile_pause::pause(&core, &found).await;
        super::reconcile_wallet::pause(&core, &found).await;
        for (code, venue, text, _, _) in &found {
            if active.insert(format!("{code}{text}")) {
                core.inner
                    .deps
                    .log(Level::Warn, "core.reconcile", venue.as_deref(), text, None)
                    .await;
                // Аудит 28.11.2026: «мало газа» — заголовок по тикеру газа площадки (core/gas_ticker.rs low_gas_text);
                // в журнал — текст как был.
                let note = match (*code, venue) {
                    ("risk.low_bnb", Some(id)) => super::gas_ticker::low_gas_text(
                        &core.inner.deps.settings,
                        &VenueId(id.clone()),
                        text,
                    ),
                    _ => text.clone(),
                };
                core.inner.deps.notify(code, venue.as_deref(), &note).await;
            }
        }
        active.retain(|k| found.iter().any(|(c, _, t, _, _)| &format!("{c}{t}") == k));
    }
}

/// Один круг сверки. Возвращает: найденные проблемы (Found), площадки, которые сверялись в круге (решение 221: круг
/// чистый только у сверенной площадки), и кошельки DEX, которые сверялись (решение 230). Пауза — в run (после
/// подтверждения).
async fn once(core: &Core) -> (Vec<Found>, HashSet<String>, CheckedWallets) {
    let deps = &core.inner.deps;
    // Решение 536: биржа только выключенной сети не сверяется (net_off.rs live); виды — копией (live берёт замок сам).
    let all = rd(&core.inner.kinds).clone();
    let venues: Vec<(VenueId, VenueKind)> = all
        .into_iter()
        .filter(|(v, _)| super::net_off::live(core, v))
        .collect();
    let mut out = vec![];
    let mut checked = HashSet::new();
    let mut wallets = CheckedWallets::new();
    let mut all = serde_json::Map::new();
    let mut free_usdt = HashMap::new();
    // Решение 132: у DEX — каждый кошелёк отдельно (свои балансы, учёт, «мало USDT/BNB»); подпись — «площадка «кошелёк»».
    for (v, kind, acc, label) in super::reconcile_holders::list(core, venues) {
        checked.insert(v.0.clone());
        // Решение 230: проблема кошелька DEX несёт его id — пауза ставится кошельку.
        let w = acc.as_ref().map(|a| a.0.clone());
        if let Some(id) = &w {
            wallets.entry(v.0.clone()).or_default().insert(id.clone());
        }
        let at = At {
            venue: Some(&v.0),
            coin: None,
        };
        // Учёт площадки до и после запроса балансов (решение 112): сверяются только монеты, по которым сделки за это
        // время не сдвинулись.
        let before = expected(core, &v, acc.as_ref());
        let hp_before = super::credit_halted::prints(core, &v);
        let g = deps.gw.get_as(&v, acc.as_ref()).await;
        let b = match &g {
            Ok(x) => x.balances().await,
            Err(e) => Err(e.clone()),
        };
        let held = stable(&before, &expected(core, &v, acc.as_ref()));
        let b = match b {
            Ok(b) => b,
            Err(e) => {
                out.push((
                    "risk.reconcile_mismatch",
                    Some(v.0.clone()),
                    format!("{label}: балансы не получены — {}", e.message),
                    Some(format!("{label}{UNAVAILABLE}")),
                    w.clone(),
                ));
                continue;
            }
        };
        // Решение 413 (четвёртое ревью С-1, пятое): пауза «баланс не читается» — проверка по тем же счетам, по которым
        // она ставится (account_balances; отметки нет — без запроса).
        if kind == VenueKind::Cex {
            // Решение 770 (критик П5.1, М2): те же балансы — в память свободных денег: рост остатка снимает «ждёт пополнения» и без панели, а чтение — отметку отказа биржи.
            super::free_cash::round(core, &v, |cur| b.iter().filter(|x| x.asset == cur).map(|x| x.free).sum());
            Box::pin(super::fact_pause::recheck_venue(core, &v)).await;
        }
        all.insert(label.clone(), json!(b));
        // Решение 140: у кошелька DEX нет строки USDT — «нет данных», не 0: ни алерта, ни перегона «отдельно».
        // Решение 770: у биржи со списком валют «мало» — по каждой; в перегон «отдельно» её деньги не идут: он копит одну валюту.
        if kind == VenueKind::Cex && crate::settings::venue_quotes::is_set(&deps.settings, &v.0) {
            super::low_cash::each(core, &v, &label, &b).await;
        } else if let Ok(q) = deps.settings.text("venue.quote_asset", at)
            && let Some(f) = super::low_cash::free_of(kind, &b, &q)
        {
            // Решение 530: в перегон «отдельно» — только площадки, чья расчётная валюта — валюта их сети (как accepts в
            // cash_sources.rs); тревога «мало» — ниже, по своей монете.
            if super::net_cash::of_venue(core, &v).is_ok_and(|n| n == q) {
                free_usdt.insert((v.clone(), acc.clone()), f);
            }
            // Решение 54: свой порог алерта по площадке, один раз на пересечение (low_cash.rs); у DEX — по кошельку.
            super::low_cash::check(core, &v, acc.as_ref(), &label, f, &q).await;
        }
        // Мало BNB на газ — по уже полученным балансам (решение 113: раньше bnb_ok запрашивал балансы кошелька второй
        // раз за круг). Резерв не задан — та же причина, что у bnb_ok.
        if kind == VenueKind::Dex {
            // Решение 416: тикер газа — dex.gas_ticker площадки DEX; не задана — та же тревога с точной причиной. Решение 641:
            // уведомление — одно на нехватку, «снова хватает» видно здесь же (low_gas.rs).
            if let Err(e) = super::low_gas::round(core, &v, acc.as_ref(), &label, &b) {
                out.push(("risk.low_bnb", Some(v.0.clone()), e, None, w.clone()));
            }
        }
        let Ok(gw) = &g else { continue };
        // Решение 413 (третье ревью С-Б, четвёртое С-2): ждущие доли без задачи (остановлены, ждут человека) — доля по
        // балансу этого же круга только запоминается для сверки (подтверждает её факт под замком перед продажей), только
        // по монетам, где они не менялись за запрос баланса.
        if kind == VenueKind::Cex {
            let hp_after = super::credit_halted::prints(core, &v);
            for key in super::credit_halted::stable(&hp_before, &hp_after) {
                if let Ok(t) = super::reconcile_key::total(kind, gw.as_ref(), &b, &key).await {
                    Box::pin(super::credit_halted::observe(core, &v, &key, t)).await;
                }
            }
            // Решение 660: доли, решённые по раннему снимку, — дорешить; до круга остатков (освобождает тихий момент).
            Box::pin(super::credit_recover::round(core, &v, gw.as_ref(), &b)).await;
            // Шестое ревью (С-3): остановленные с остатком «не присвоено» — решение в тихий момент счёта.
            Box::pin(super::credit_rest_park::round(core, &v)).await;
        }
        for (key, need) in &held {
            let ev = &v;
            // Решение 211 (ревью В2): у кошелька DEX — остаток по адресу (reconcile_key.rs), у биржи — строки по тикеру.
            let ticker = &super::reconcile_key::name(core, key);
            // Ключ уведомления — в прежнем формате «площадка/тикер», адрес только в тексте (второе ревью 211, п.9).
            let short = super::reconcile_key::short(core, key);
            let total = match super::reconcile_key::total(kind, gw.as_ref(), &b, key).await {
                Ok(t) => t,
                Err(e) => {
                    let text = format!("{label}: {ticker}: {e}");
                    let k = Some(format!("{label}/{short}"));
                    let found = (
                        "risk.reconcile_mismatch",
                        Some(ev.0.clone()),
                        text,
                        k,
                        w.clone(),
                    );
                    out.push(found);
                    continue;
                }
            };
            // BNB на DEX (решение 62): нативный + WBNB (адаптер отдаёт WBNB в locked строки BNB) минус резерв на газ —
            // резерв монетами сделки не считается; резерв не задан — сверить нельзя, это и есть причина.
            let native = super::reconcile_key::is_native_key_at(core, ev, key);
            let have = match super::native::spendable(core, ev, native, ticker, total) {
                Ok(h) => h,
                Err(e) => {
                    out.push((
                        "risk.reconcile_mismatch",
                        Some(ev.0.clone()),
                        e,
                        None,
                        w.clone(),
                    ));
                    continue;
                }
            };
            if have < *need {
                out.push((
                    "risk.reconcile_mismatch",
                    Some(ev.0.clone()),
                    format!("{label}: {ticker} по учёту {need}, на площадке {have}"),
                    Some(format!("{label}/{short}")),
                    w.clone(),
                ));
            }
        }
    }
    let ex = lk(&core.inner.exposure).clone();
    // Решение 118 (Я-21): вложено по монетам — ключ «тикер (адрес коротко)»: монеты с одним тикером не склеиваются.
    let per_coin: HashMap<String, Decimal> = ex
        .per_coin
        .iter()
        .map(|(a, v)| (super::coin_key::label(a), *v))
        .collect();
    core.inner.live.send(CoreEvent::Balances(
        json!({ "venues": all, "in_transit_usd": ex.in_transit, "per_coin_usd": per_coin }),
    ));
    super::cash_return::separate(core, &free_usdt).await;
    (out, checked, wallets)
}
