//! Файл: core/reconcile_wallet.rs
//! Что делает: пауза КОШЕЛЬКА DEX от сверки балансов и её автоснятие (решение 230, Тигран 08.11.2026). У DEX сверка
//! идёт по каждому кошельку отдельно (решение 132, reconcile_holders.rs); до решения 230 подтверждённая проблема
//! одного кошелька ставила паузу всей площадке DEX (решение 221) — останавливались все кошельки. Теперь:
//! (1) подтверждённая проблема кошелька (монет меньше, чем по учёту кошелька, или его балансы не получены — после
//!     ledger.reconcile_confirm_rounds кругов, как у площадки) ставит паузу только ЭТОМУ кошельку (Risk.wallet_paused,
//!     wallet_pause.rs), если он ещё не на паузе: новые сделки этим кошельком не начинаются, остальные кошельки
//!     торгуют; журнал core.control с именем кошелька; короткое сообщение risk.reconcile_paused — чат «Неудачные»
//!     (роль Failures, notify/routes.rs) и «Общий» по настройкам события;
//! (2) если по ЭТОМУ кошельку ledger.reconcile_confirm_rounds кругов подряд чистые (кошелёк сверялся в круге и нет ни
//!     одной его проблемы risk.reconcile_mismatch — ни подтверждённой, ни ждущей кругов) — пауза снимается сама,
//!     журнал core.control и risk.reconcile_resumed с именем кошелька (как 221б у площадки);
//! (3) «Снять паузу» человеком — Core::resume_wallet (wallet_pause.rs): пауза снята, счёт кругов забывается.
//! Здесь же — текст короткого сообщения о паузе (paused_text), его берёт и пауза площадки (reconcile_pause.rs).
//! Аудит Base/Ethereum (28.11.2026): пауза, проверка и автоснятие — по паре (площадка DEX, кошелёк), ключ —
//! wallet_pause::key; сверенные кошельки reconcile.rs группирует по той же площадке.
//! Кто вызывает: core/reconcile.rs (run), reconcile_pause.rs (paused_text), тесты.
//! От чего зависит: engine.rs, risk.rs, wallet_pause.rs, reconcile_pause.rs (Lift, need, MISMATCH, PAUSED),
//! reconcile.rs (Found), settings/accounts (имя кошелька), notify/human.rs (значок PAUSE), notify/routes.rs (Tag).
//! Настройки: ledger.reconcile_confirm_rounds (через reconcile_pause::need).

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::notify::human::PAUSE;
use crate::notify::routes::Tag;
use crate::storage::journal::Level;

use super::engine::{Core, lk};
use super::reconcile::Found;
use super::reconcile_pause::{Lift, MISMATCH, PAUSED, need};
use super::wallet_causes::STAYS;
use super::wallet_pause::WalletPause;

/// Площадка DEX → кошельки, для которых в этом круге запрашивался баланс.
pub type CheckedWallets = HashMap<String, HashSet<String>>;

/// Подтверждённые проблемы сверки по кошелькам DEX: (площадка DEX, id кошелька) → тексты проблем. Аудит Base/Ethereum:
/// кошелёк один на все сети (решение 432) — проблемы разных площадок не сливаются (раньше площадка перезаписывалась
/// последней). Принимает: подтверждённые проблемы круга. Ошибок нет.
pub fn mismatch_by_wallet(found: &[Found]) -> BTreeMap<(String, String), Vec<String>> {
    let mut out: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for f in found.iter().filter(|f| f.0 == MISMATCH) {
        if let Some(w) = &f.4 {
            let venue = f.1.clone().unwrap_or_default();
            out.entry((venue, w.clone())).or_default().push(f.2.clone());
        }
    }
    out
}

/// Круг кошелька на площадке чистый: кошелёк сверялся в этом круге и среди всех проблем круга нет ни одной его проблемы
/// risk.reconcile_mismatch на этой площадке DEX.
pub fn is_clean(wallet: &str, venue: &str, checked: &CheckedWallets, all: &[Found]) -> bool {
    checked
        .get(venue)
        .is_some_and(|wallets| wallets.contains(wallet))
        && !all.iter().any(|f| {
            f.0 == MISMATCH && f.4.as_deref() == Some(wallet) && f.1.as_deref() == Some(venue)
        })
}

/// Короткое сообщение о паузе от сверки: «⏸ Пауза <кто>: расхождение сверки — <монета> по учёту X, на площадке Y.
/// Снимется сама, когда балансы сойдутся». Подпись строки сверки («mexc: », «bsc_dex «Основной»: ») из текстов
/// убирается — «кто» уже в начале. Принимает: кто (площадка или «кошелёк «имя»»), подпись строки сверки, тексты
/// проблем. Ошибок нет.
pub fn paused_text(who: &str, label: &str, texts: &[&str]) -> String {
    let prefix = format!("{label}: ");
    let what: Vec<&str> = texts
        .iter()
        .map(|t| t.strip_prefix(prefix.as_str()).unwrap_or(t))
        .collect();
    format!(
        "{PAUSE} Пауза {who}: расхождение сверки — {}. Снимется сама, когда балансы сойдутся",
        what.join("; ")
    )
}

/// Ставит паузу кошельку с подтверждённой проблемой сверки, если он ещё не на паузе; журнал core.control, короткое
/// сообщение risk.reconcile_paused. Принимает: ядро, подтверждённые проблемы круга. Ошибок нет.
pub async fn pause(core: &Core, found: &[Found]) {
    let n = need(core);
    for ((venue, wallet), texts) in mismatch_by_wallet(found) {
        let name = core
            .inner
            .deps
            .settings
            .accounts()
            .wallet(&wallet)
            .map_or_else(|| wallet.clone(), |w| w.name);
        let p = WalletPause {
            name,
            venue: venue.clone(),
            why: format!("сверка балансов: {}", texts.join("; ")),
            wallet: wallet.clone(),
        };
        // Аудит Base/Ethereum: ключ паузы — пара (площадка DEX, кошелёк), wallet_pause::key.
        let id =
            super::wallet_pause::key(core, &crate::core::types::VenueId(venue.clone()), &wallet);
        let fresh = {
            let mut r = lk(&core.inner.risk);
            // Расхождение уже записано — остаётся первое; другие причины не трогаются.
            super::wallet_causes::put(&mut r, &id, p.clone())
        };
        if !fresh {
            continue;
        }
        super::risk::publish(core);
        let text = format!(
            "Пауза: {} ({venue}, {id}) — расхождение при сверке балансов: {}. Новые сделки этим кошельком не \
             начинаются, остальные кошельки торгуют. Снимется сама, когда по кошельку расхождений не будет {n} кругов \
             сверки подряд (решение 230)",
            p.who(),
            texts.join("; ")
        );
        let deps = &core.inner.deps;
        deps.log(Level::Info, "core.control", Some(&venue), &text, None)
            .await;
        // Подпись строки сверки кошелька — как в reconcile_holders.rs: «площадка «имя»».
        let label = format!("{venue} «{}»", p.name);
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        let short = paused_text(&p.who(), &label, &refs);
        // Решение 408: «Снять паузу кошелька» на тревоге (c:wr — то же, что меню /menu).
        let acts = vec![crate::notify::acts::resume_wallet(&id, &p.name)];
        deps.notify_tagged_acts(PAUSED, Some(&venue), &short, Tag::Plain, acts)
            .await;
    }
}

/// Круг сверки для автоснятия пауз кошельков: чистый круг кошелька считается; набралось кругов подряд — пауза
/// снимается, журнал core.control и risk.reconcile_resumed. Принимает: ядро, счётчик, сверенные кошельки, все проблемы
/// круга. Ошибок нет.
pub async fn maybe_lift(core: &Core, lift: &mut Lift, checked: &CheckedWallets, all: &[Found]) {
    // Решение 618: причину «квитанция» снимает зачисление её переводов или человек, не сверка.
    let ours = |w: &str| !w.starts_with(super::wallet_unread::WHY);
    // Аудит Base/Ethereum: пауза — по паре (площадка DEX, кошелёк); чистый круг считается по этой паре.
    let marked: Vec<(String, String, String)> = lk(&core.inner.risk)
        .wallet_paused
        .iter()
        .filter(|(_, p)| super::wallet_causes::any(p, ours))
        .map(|(k, p)| (k.clone(), p.wallet.clone(), p.venue.clone()))
        .collect();
    let keys: HashSet<String> = marked.iter().map(|(k, _, _)| k.clone()).collect();
    lift.retain(&keys);
    let n = need(core);
    for (id, wallet, venue) in marked {
        if !lift.round(&id, true, is_clean(&wallet, &venue, checked, all), n) {
            continue;
        }
        let lifted = super::wallet_causes::lift(&mut lk(&core.inner.risk), &id, ours);
        let Some((p, stays)) = lifted else {
            continue;
        };
        super::cycle_errors::forget(core, &id); // решение 638-4: пауза снята — счёт откатов кругов с нуля
        super::risk::publish(core);
        // Решение 567 (Н1): пауза после серии откатов циклов (cycle_errors.rs) снимается тем же автоснятием — свой текст.
        let text = if p.why.starts_with(super::cycle_errors::WHY) {
            let who = p.who();
            format!(
                "Пауза {who} после откатов циклов снята сама: сверка чиста {n} кругов подряд; циклы возобновлены"
            )
        } else {
            format!(
                "Пауза: {} ({}, {id}) от сверки балансов снята сама: расхождений нет {n} кругов сверки подряд \
             (решение 230)",
                p.who(),
                p.venue
            )
        };
        let text = text + if stays { STAYS } else { "" };
        let deps = &core.inner.deps;
        deps.log(Level::Info, "core.control", Some(&p.venue), &text, None)
            .await;
        deps.notify("risk.reconcile_resumed", Some(&p.venue), &text)
            .await;
    }
}
