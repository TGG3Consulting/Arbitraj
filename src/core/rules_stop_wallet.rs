//! Файл: core/rules_stop_wallet.rs
//! Что делает: решение 496 (меняет решения 64 и 231) — «исход неизвестен» у транзакции кошелька площадки DEX ставит на
//! паузу только этот кошелёк (учёт — wallet_outcome.rs), а не всю площадку: остальные кошельки и биржи торгуют.
//! Операция с опросом (продажа, покупка, вывод сделки — исход выясняет её задача, outcome_resolve.rs) учитывается по
//! ключу «чем найти»; без ключа или без заданных сроков — «только человек». Операция без опроса (разрешение заранее)
//! ставит основание «ждём очередь»: исход установит адаптер, пауза снимется событием очереди «свободна». Если очередь
//! кошелька уже свободна (событие прошло раньше ошибки) — основание не ставится; запись о кошельке в карте очередей
//! отсутствует — ставится, как при занятой (аудит F-5, К13).
//! Уведомления send.outcome_unknown и risk.stop — те же события, текст про кошелёк, кнопка «Снять паузу кошелька».
//! Кто вызывает: rules_stop.rs (outcome — когда площадка вида DEX и кошелёк операции известен).
//! От чего зависит: wallet_outcome.rs, wallet_pause.rs, outcome_resolve.rs (cfg, key_of), rules_apply.rs (tg_error),
//! risk.rs, engine.rs (рынок: карта очередей), notify.
//! Настройки: risk.outcome_poll_s, risk.outcome_max_s (через outcome_resolve::cfg).

use crate::core::types::{DexAccountId, VenueId, WalletQueueState};
use crate::gateway::errors::GatewayError;
use crate::notify::human::{self as h, Msg};

use super::engine::{Core, lk};
use super::wallet_outcome::{self, How};
use super::wallet_pause::{self, WalletPause};

/// Свободна ли очередь кошелька по карте очередей ядра (нет записи — не «свободна»). Ошибок нет.
fn queue_is_free(core: &Core, venue: &VenueId, acc: &DexAccountId) -> bool {
    let m = crate::market_rd!(core.inner.market);
    matches!(
        m.queues.get(&(venue.clone(), Some(acc.clone()))),
        Some(WalletQueueState::Free)
    )
}

/// Что делает: пауза кошелька «исход неизвестен» и уведомления (если пауза новая). Принимает: ядро, операцию,
/// площадку DEX, сделку, ошибку, кошелёк операции, есть ли у операции опрос исхода. Ошибок нет.
pub(super) async fn outcome(
    core: &Core,
    op: &str,
    venue: &VenueId,
    deal: Option<&str>,
    err: &GatewayError,
    acc: &DexAccountId,
    polled: bool,
) {
    let cfg = super::outcome_resolve::cfg(core, venue);
    let key = super::outcome_resolve::key_of(err).filter(|_| cfg.is_some());
    let why = match (polled, &key, cfg) {
        (false, ..) => format!(
            "{op}: исход транзакции неизвестен — пауза снимется, когда очередь кошелька освободится"
        ),
        (true, Some(_), Some(c)) => format!(
            "{op}: исход транзакции неизвестен — бот выясняет сам (каждые {} с, до {} с)",
            c.every.as_secs(),
            c.max.as_secs()
        ),
        _ => format!("{op}: исход транзакции неизвестен — нужна ручная проверка"),
    };
    let accounts = core.inner.deps.settings.accounts();
    let name = accounts
        .wallet(&acc.0)
        .map_or_else(|| acc.0.clone(), |w| w.name);
    let wkey = wallet_pause::key(core, venue, &acc.0);
    let pause = WalletPause {
        name: name.clone(),
        venue: venue.0.clone(),
        why: why.clone(),
        wallet: acc.0.clone(),
    };
    // Операция без опроса: очередь уже свободна — судьба nonce установлена, ждать нечего.
    if !polled && queue_is_free(core, venue, acc) {
        return;
    }
    let how = if polled {
        How::Polled(key.as_deref())
    } else {
        How::AwaitQueue
    };
    let fresh = wallet_outcome::put(&mut lk(&core.inner.risk), &wkey, pause, how);
    // Событие «свободна» могло пройти между чтением карты и записью паузы — основание снимается сразу.
    if !polled && queue_is_free(core, venue, acc) {
        wallet_outcome::queue_free(&mut lk(&core.inner.risk), &wkey);
        super::risk::publish(core);
        return;
    }
    if !fresh {
        return;
    }
    super::risk::publish(core);
    let deps = &core.inner.deps;
    let todo = match (polled, key.is_some()) {
        (false, _) => "ничего — пауза снимется, когда очередь кошелька освободится (адаптер установит судьбу nonce)"
            .to_string(),
        (true, true) => format!(
            "ничего — бот ищет операцию на {} по её ID; не найдёт за срок — придёт «Исход операции бот не выяснил»",
            h::venue(&venue.0)
        ),
        (true, false) => format!(
            "проверить на {}, прошла ли операция, затем «Снять паузу» кошелька «{name}»",
            h::venue(&venue.0)
        ),
    };
    let tg = super::rules_apply::tg_error("send.outcome_unknown", op, venue, deal, err)
        .line(format!(
            "Кошелёк «{name}» ({}) на паузе: исход транзакции неизвестен",
            venue.0
        ))
        .todo(todo)
        .render();
    let acts = || vec![crate::notify::acts::resume_wallet(&wkey, &name)];
    deps.notify_acts("send.outcome_unknown", Some(&venue.0), &tg, acts())
        .await;
    let stop = Msg::new(h::STOP, format!("Кошелёк «{name}» ({}) на паузе", h::venue(&venue.0)))
        .reason(&why)
        .line("Остальные кошельки и биржи торгуют")
        .todo("разобраться с причиной или дождаться снятия; «Снять паузу» кошелька — на экране «Управление»")
        .render();
    deps.notify_acts("risk.stop", Some(&venue.0), &stop, acts())
        .await;
}
