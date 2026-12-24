//! Подписка на открытые аттестации Angstrom. Каждая подпись проходит контрактную
//! проверку на конкретном дочернем блоке перед использованием в денежном плане.
//! Отказ — с причиной (настройка, обрыв потока, аттестация не того блока); свой Ping — venue.ws_ping_ms
//! (не задан — без Ping, тишина дольше venue.ws_silence_ms рвёт поток). Проверка связки тишины и Ping со временем
//! блока сети — angstrom_check.rs («Проверить подключение»).
//! Кто вызывает: exec/angstrom_plan.rs, pools/angstrom_ladder.rs, pools/angstrom_check.rs.
//! Настройки: dex.angstrom_attestation_ws [DEX], venue.ws_silence_ms, venue.ws_ping_ms, http.timeout_ms.
use crate::venues::bsc_dex::ctx::Ctx;
use alloy_primitives::Bytes;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::JoinHandle, time::timeout};
use tokio_tungstenite::tungstenite::Message;

// UnlockHook.beforeSwap делит data на address(bytes20(data[:20])) и произвольные bytes data[20:].
// https://github.com/SorellaLabs/angstrom/blob/462a7f2a84dfbe34b61d88d4eb2dadeeae0ce94c/contracts/src/modules/UnlockHook.sol
const NODE_ADDRESS_BYTES: usize = 20;
const METHOD: &str = "consensus_subscribeEmptyBlockAttestations";
/// Начало причины «аттестация не того блока» — обычное состояние между блоками (angstrom_ladder.rs не пишет её
/// в журнал, в отличие от причин настройки и обрыва).
pub(in crate::venues::bsc_dex) const STALE: &str = "аттестация блока";
struct Feed {
    endpoint: String,
    demand: Arc<Mutex<Instant>>,
    latest: watch::Receiver<Option<(u64, Bytes)>>,
    /// Почему поток закончился (receive вернул причину) — для текста отказа for_child.
    ended: Arc<Mutex<Option<String>>>,
    task: JoinHandle<()>,
}
impl Drop for Feed {
    fn drop(&mut self) {
        self.task.abort();
    }
}
type Streams = HashMap<(&'static str, &'static str), Feed>;
static STREAMS: LazyLock<Mutex<Streams>> = LazyLock::new(Mutex::default);
/// Причина последнего обрыва потока по (площадка, DEX): поток снят из STREAMS, причина остаётся для отказа.
static ENDED: LazyLock<Mutex<HashMap<(&'static str, &'static str), String>>> =
    LazyLock::new(Mutex::default);

/// Что делает: держит подписку на аттестации, пока есть спрос. Принимает: адрес, тишину (venue.ws_silence_ms),
/// время подключения, свой Ping (venue.ws_ping_ms; None — без Ping), отметку спроса, канал аттестаций.
/// Возвращает: причину конца потока (тишина, обрыв, ответ не по формату, спроса нет). Ошибок иных нет.
async fn receive(
    url: String,
    idle: Duration,
    connect: Duration,
    ping: Option<Duration>,
    last: Arc<Mutex<Instant>>,
    send: watch::Sender<Option<(u64, Bytes)>>,
) -> String {
    let (mut ws, _) = match timeout(connect, tokio_tungstenite::connect_async(url.as_str())).await {
        Err(_) => {
            return format!(
                "подключение дольше http.timeout_ms ({} мс)",
                connect.as_millis()
            );
        }
        Ok(Err(e)) => return format!("подключение не удалось: {e}"),
        Ok(Ok(c)) => c,
    };
    let sub = json!({"jsonrpc":"2.0","method":METHOD,"params":[],"id":1}).to_string();
    if let Err(e) = ws.send(Message::Text(sub.into())).await {
        return format!("подписка {METHOD} не отправлена: {e}");
    }
    let mut subscription = None;
    // Свой Ping держит тихое соединение (Pong — тоже кадр, тишина не наступает); без venue.ws_ping_ms — без Ping.
    let mut pinger = ping.map(tokio::time::interval);
    loop {
        let tick = async {
            match pinger.as_mut() {
                Some(i) => {
                    i.tick().await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        let msg = tokio::select! {
            m = timeout(idle, ws.next()) => m,
            _ = tick => {
                if let Err(e) = ws.send(Message::Ping(Vec::new().into())).await {
                    return format!("Ping не отправлен: {e}");
                }
                continue;
            }
        };
        let msg = match msg {
            Err(_) => {
                return format!(
                    "тишина дольше venue.ws_silence_ms ({} мс){}",
                    idle.as_millis(),
                    if ping.is_none() {
                        ", venue.ws_ping_ms не задан"
                    } else {
                        ""
                    }
                );
            }
            Ok(None) => return "сервер закрыл соединение".into(),
            Ok(Some(Err(e))) => return format!("обрыв: {e}"),
            Ok(Some(Ok(m))) => m,
        };
        if last.lock().map(|t| t.elapsed() > idle).unwrap_or(true) {
            return "спроса нет дольше venue.ws_silence_ms — поток закрыт".into();
        }
        let Message::Text(t) = msg else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&t) else {
            return "сообщение не JSON".into();
        };
        if v["id"] == 1 {
            match v["result"].as_str() {
                Some(id) => subscription = Some(id.to_owned()),
                None => return format!("подписка {METHOD} отклонена: {}", v["error"]),
            }
            continue;
        }
        if v["method"] != METHOD
            || subscription.is_none()
            || v["params"]["subscription"].as_str() != subscription.as_deref()
        {
            continue;
        }
        let r = &v["params"]["result"];
        let (Some(height), Some(data)) = (
            r["block"].as_u64(),
            r["data"].as_str().and_then(|d| d.parse::<Bytes>().ok()),
        ) else {
            return "аттестация без block/data по формату".into();
        };
        send.send_replace(Some((height, data)));
    }
}

/// Пустое уведомление предупреждает об ожидаемом пакете. Его приём сам по себе не открывает следующий блок.
/// Принимает: окружение, DEX, родительский блок. Возвращает: данные аттестации для дочернего блока или причину
/// отказа (настройка не задана, адрес не wss://, поток ещё без аттестаций или оборвался, аттестация не того блока).
pub(in crate::venues::bsc_dex) fn for_child(
    ctx: &Ctx,
    id: &'static str,
    parent: u64,
) -> Result<Bytes, String> {
    let url = ctx
        .dex_text("dex.angstrom_attestation_ws", id)
        .map_err(|e| e.message)?;
    if !url.starts_with("wss://") {
        return Err(format!("dex.angstrom_attestation_ws не wss:// ({url})"));
    }
    let key = (ctx.place.id, id);
    let poisoned = || "поток аттестаций: блокировка испорчена".to_string();
    let mut feeds = STREAMS.lock().map_err(|_| poisoned())?;
    let mut ended = ENDED.lock().map_err(|_| poisoned())?;
    feeds.retain(|k, f| {
        if !f.task.is_finished() {
            return true;
        }
        if let Some(why) = f.ended.lock().ok().and_then(|mut w| w.take()) {
            ended.insert(*k, why);
        }
        false
    });
    if feeds.get(&key).is_none_or(|f| f.endpoint != url) {
        let idle = Duration::from_millis(ctx.int("venue.ws_silence_ms").map_err(|e| e.message)?);
        let limit = ctx.timeout().map_err(|e| e.message)?;
        let ping = ctx.int("venue.ws_ping_ms").ok().map(Duration::from_millis);
        let demand = Arc::new(Mutex::new(Instant::now()));
        let (send, latest) = watch::channel(None);
        let why = Arc::new(Mutex::new(None));
        let reader = receive(url.clone(), idle, limit, ping, demand.clone(), send);
        let slot = why.clone();
        let task = super::super::uni_runtime::home().spawn(async move {
            let end = reader.await;
            if let Ok(mut w) = slot.lock() {
                *w = Some(end);
            }
        });
        let f = Feed {
            endpoint: url,
            demand,
            latest,
            ended: why,
            task,
        };
        feeds.insert(key, f);
    }
    let f = feeds.get(&key).ok_or_else(poisoned)?;
    if let Ok(mut d) = f.demand.lock() {
        *d = Instant::now();
    }
    let saved = f.latest.borrow();
    let Some((announced, data)) = saved.as_ref() else {
        let before = ended
            .get(&key)
            .map(|w| format!("; прошлый поток: {w}"))
            .unwrap_or_default();
        return Err(format!("аттестаций ещё нет (поток открыт заново){before}"));
    };
    if !candidate(*announced, parent, data) {
        return Err(format!(
            "{STALE} {announced}, нужен {parent} или следующий (данных {} байт)",
            data.len()
        ));
    }
    Ok(data.clone())
}

fn candidate(announced: u64, parent: u64, data: &[u8]) -> bool {
    (announced == parent || Some(announced) == parent.checked_add(1))
        && data.len() >= NODE_ADDRESS_BYTES
}

#[cfg(test)]
mod tests {
    use super::candidate;
    #[test]
    fn node_address_is_a_prefix_and_the_contract_checks_the_signature() {
        for len in [0, 19] {
            assert!(!candidate(9, 9, &vec![1; len]));
        }
        for len in [20, 21, 85] {
            let data = vec![1; len];
            assert!(candidate(9, 9, &data) && candidate(10, 9, &data));
            assert!(!candidate(8, 9, &data));
        }
    }
}
