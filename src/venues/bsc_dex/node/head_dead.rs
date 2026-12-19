//! Файл: venues/bsc_dex/node/head_dead.rs
//! Что делает: TASKS (решение 282, открыто п. 1) — узел не отвечает уже при подписке DEX (eth_blockNumber в
//! pools/market.rs subscribe): подписка не начинается, опроса блоков нет, и «блок не растёт» (head_stall.rs) не
//! срабатывает. Здесь — одно событие dex.node_stalled «узел не ответил при подписке» и одно dex.node_resumed, когда
//! подписка снова дошла до узла. Ядро повторяет подписку только по толчку пересборки (core/rebuild.rs), а не по
//! таймеру, поэтому порог простоя не ждётся: сообщение — при первом отказе. Работает, как и head_stall.rs, только при
//! заданном bsc.node_stall_alert_s; коды событий — те же (включение на экране «Уведомления» прежнее).
//! «Сообщено» ставится только после ушедшего события; журнал venue.head_stall — один раз на переход. Простой номера
//! уже сообщён (head_stall.rs: узел завис после подписки, пересборка упала) — второго dex.node_stalled нет.
//! Кто вызывает: pools/market.rs subscribe. От чего зависит: node/head_stall.rs (Stall, коды, порог),
//! node/head_stall_send.rs (отправка), storage/journal.
//! Настройки: bsc.node_stall_alert_s (включатель, значение не используется).
use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::head_stall::{CODE_RESUMED, CODE_STALLED, Stall};

/// Состояние «узел не ответил при подписке».
#[derive(Default)]
pub struct Dead {
    /// Событие «не ответил» ушло ядру.
    told: bool,
    /// Запись журнала текущего перехода уже сделана (событие ещё не ушло).
    said: bool,
}

/// Переход (чистая, тестируется). Принимает: сообщено ли «не ответил»; ответил ли узел; задан ли порог.
/// Возвращает: новое «сообщено» и что отправить (Some(true) — «не ответил», Some(false) — «снова отвечает»).
pub fn decide(told: bool, answered: bool, enabled: bool) -> (bool, Option<bool>) {
    match (enabled, answered, told) {
        (false, ..) => (false, None),
        (true, false, false) => (true, Some(true)),
        (true, true, true) => (false, Some(false)),
        (true, answered, _) => (!answered, None),
    }
}

/// Текст сообщения. Принимает: «не ответил» ли, ошибку узла. Возвращает: текст. Ошибок нет.
pub fn text(down: bool, error: Option<&str>) -> String {
    if down {
        format!(
            "Опрос eth_blockNumber при подписке на рынок: ошибка — {}\nПодписка DEX не началась: опроса блоков, котировок \
             и сделок на этой сети нет. Повтор — при следующей пересборке подписки или изменении настроек.\n\
             Сообщение «блоки снова идут» придёт, когда подписка дойдёт до узла; повторов нет.",
            error.unwrap_or("нет ответа")
        )
    } else {
        "Узел снова ответил при подписке на рынок — опрос блоков запущен.".into()
    }
}

impl Stall {
    /// Итог eth_blockNumber при подписке → уведомление (см. шапку). Принимает: окружение, ответ узла.
    /// Возвращает: тот же ответ (вызывающий решает по нему, начинать ли подписку).
    pub async fn at_subscribe<T>(&self, ctx: &Ctx, answer: GatewayResult<T>) -> GatewayResult<T> {
        let error = answer.as_ref().err().map(|e| e.message.clone());
        // Простой номера уже сообщён (head_stall.rs) — второго «узел встал» нет; «снова идут» пришлёт head_stall.
        let stalled = error.is_some() && self.stalled().await;
        let mut st = self.dead.lock().await;
        if stalled && !st.told {
            return answer;
        }
        let (next, change) = decide(st.told, error.is_none(), Stall::limit(ctx).is_some());
        let Some(down) = change else {
            (st.told, st.said) = (next, false);
            return answer;
        };
        let msg = text(down, error.as_deref());
        let net = ctx.net_label();
        let (level, code, head) = if down {
            (Level::Warn, CODE_STALLED, format!("Узел {net}: не ответил при подписке"))
        } else {
            (Level::Info, CODE_RESUMED, format!("Узел {net}: блоки снова идут"))
        };
        let first = !st.said;
        if first {
            ctx.log(level, "venue.head_stall", format!("{head}\n{msg}"), None).await;
        }
        let out = self.out.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if super::head_stall_send::send(out, ctx, code, msg, first).await {
            (st.told, st.said) = (next, false);
        } else {
            st.said = true;
        }
        answer
    }
}
