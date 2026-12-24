//! Файл: venues/bsc_dex/node/endpoint_chain.rs
//! Что делает: подтверждения физической сети конечной HTTP-точки площадки с профилем сети (Base, Ethereum).
//! Аудит settle-node п. 11, 12: ключ подтверждения — эффективный адрес (с ключом провайдера) и ожидаемая сеть
//! (chainId профиля и dex.evm_chain_id), а не общее поколение настроек: сохранение посторонней настройки подтверждение
//! не снимает (раньше каждый запрос после любого сохранения шёл с лишним eth_chainId). Сменили адрес, ключ или сеть —
//! другой ключ, сверка заново. Подтверждение снимается только ответом другой сети (forget) и проверкой подключения
//! (invalidate), а не транспортным сбоем (таймаут, 5xx, 429). Параллельные запросы к неподтверждённой точке ждут одну
//! сверку (gate — single-flight, chain_seen.rs verify_http).
//! Решение 627: «сеть не названа» — адрес только принимает транзакции и eth_chainId не знает; это не «подтверждена»: такой
//! адрес годится для отправки, но не для чтения (node/chain_send.rs).
//! Кто вызывает: node/{chain_seen, chain_send}.rs.
//! От чего зависит: ctx.rs, send/gas_mode.rs, tokio (Mutex), alloy_primitives.
//! Настройки: dex.evm_chain_id (endpoint — ключ точки из адреса и ожидаемой сети; из chain_seen.rs, решение 630).
use alloy_primitives::B256;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Ключ точки: хеш (адрес ‖ dex.evm_chain_id) и ожидаемый chainId точки (профиль сети).
pub(super) type Endpoint = (B256, u64);

/// Состояние точки: подтверждена ли, «сеть не названа» (решение 627), эпоха (растёт при снятии) и замок одной сверки.
#[derive(Default)]
struct Entry {
    confirmed: bool,
    unnamed: bool,
    epoch: u64,
    gate: Arc<tokio::sync::Mutex<()>>,
}

/// Свои замки сверки по точкам.
type Gates = Arc<Mutex<HashMap<Endpoint, Arc<tokio::sync::Mutex<()>>>>>;

/// Подтверждения точек окружения; второе поле — свои замки сверки (решение 640-а), пусто — общие. Дешёво клонируется.
#[derive(Default, Clone)]
pub(super) struct Endpoints(Arc<Mutex<HashMap<Endpoint, Entry>>>, Option<Gates>);

impl super::chain_seen::Seen {
    /// Те же подтверждения со своими замками сверки: служба вселенной в своей среде (uni_runtime.rs) не держит замок, которого
    /// ждёт сделка. Ошибок нет.
    pub(in crate::venues::bsc_dex) fn apart(&self) -> Self {
        let mut own = self.clone();
        own.verified.1 = Some(Gates::default());
        own
    }
}

impl Endpoints {
    /// Что делает: подтверждена ли точка. Принимает: ключ. Ошибок нет.
    pub fn confirmed(&self, key: Endpoint) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key)
            .is_some_and(|e| e.confirmed)
    }

    /// Решение 627: в точку можно слать транзакции — сеть подтверждена или не названа. Принимает: ключ. Ошибок нет.
    pub fn sendable(&self, key: Endpoint) -> bool {
        let entries = self.0.lock().unwrap_or_else(|p| p.into_inner());
        entries.get(&key).is_some_and(|e| e.confirmed || e.unnamed)
    }

    /// Решение 627: точка ответила «метода нет». Снята во время сверки (эпоха другая) — не запоминается. Ошибок нет.
    pub fn note_unnamed(&self, key: Endpoint, epoch: u64) {
        let mut entries = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = entries.get_mut(&key).filter(|e| e.epoch == epoch) {
            e.unnamed = true;
        }
    }

    /// Что делает: замок одной сверки точки и текущая эпоха. Принимает: ключ. Возвращает: (замок, эпоха). Ошибок нет.
    pub fn gate(&self, key: Endpoint) -> (Arc<tokio::sync::Mutex<()>>, u64) {
        let mut entries = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let e = entries.entry(key).or_default();
        let own = self.1.as_ref().map(|g| g.lock().unwrap_or_else(|p| p.into_inner()).entry(key).or_default().clone());
        (own.unwrap_or_else(|| e.gate.clone()), e.epoch)
    }

    /// Что делает: эпоха точки (для подтверждения ответа на запрошенный eth_chainId). Ошибок нет.
    pub fn epoch(&self, key: Endpoint) -> u64 {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(key)
            .or_default()
            .epoch
    }

    /// Что делает: снимает подтверждение (ответ другой сети, проверка подключения). Принимает: ключ. Ошибок нет.
    pub fn forget(&self, key: Endpoint) {
        if let Some(e) = self
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(&key)
        {
            (e.confirmed, e.unnamed) = (false, false);
            e.epoch = e.epoch.wrapping_add(1);
        }
    }

    /// Что делает: подтверждает точку, если с начала сверки подтверждение не снимали (эпоха та же).
    /// Принимает: ключ, эпоху начала сверки. Возвращает: подтверждена ли. Ошибок нет.
    pub fn confirm(&self, key: Endpoint, epoch: u64) -> bool {
        let mut entries = self.0.lock().unwrap_or_else(|p| p.into_inner());
        match entries.get_mut(&key).filter(|e| e.epoch == epoch) {
            Some(e) => {
                e.confirmed = true;
                true
            }
            None => false,
        }
    }
}

/// Ключ точки: хеш (адрес ‖ dex.evm_chain_id) и ожидаемый chainId (gas_mode::endpoint_chain). None — у площадки нет
/// профиля сети (BSC): сверки нет.
pub(super) fn endpoint(ctx: &super::super::ctx::Ctx, url: &str) -> Option<Endpoint> {
    let expected = super::super::send::gas_mode::endpoint_chain(ctx)?;
    let want = ctx.chain_id().unwrap_or_default();
    let mut bytes = url.as_bytes().to_vec();
    bytes.extend_from_slice(&want.to_be_bytes());
    Some((alloy_primitives::keccak256(&bytes), expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Подтверждение держится до ответа другой сети / проверки подключения; старая сверка после снятия его не
    /// восстанавливает; другой адрес или другая сеть — другой ключ.
    #[test]
    fn confirmation_survives_until_forget_and_is_per_endpoint() {
        let c = Endpoints::default();
        let key = (alloy_primitives::keccak256("public"), 8453);
        assert!(!c.confirmed(key));
        let (_, first) = c.gate(key);
        assert!(c.confirm(key, first));
        assert!(c.confirmed(key));
        assert!(!c.confirmed((key.0, 1)));
        assert!(!c.confirmed((alloy_primitives::keccak256("rotated-key-url"), 8453)));
        c.forget(key);
        assert!(!c.confirmed(key));
        assert!(
            !c.confirm(key, first),
            "сверка, начатая до снятия, не подтверждает"
        );
        let now = c.epoch(key);
        assert!(c.confirm(key, now));
        assert!(c.confirmed(key));
    }

    /// Решение 627: «сеть не названа» разрешает отправку, но подтверждением не считается; снимается вместе с ним.
    #[test]
    fn unnamed_endpoint_may_send_but_is_not_confirmed() {
        let c = Endpoints::default();
        let key = (alloy_primitives::keccak256("sequencer"), 8453);
        let (_, first) = c.gate(key);
        assert!(!c.sendable(key));
        c.note_unnamed(key, first);
        assert!(c.sendable(key) && !c.confirmed(key));
        c.forget(key);
        assert!(!c.sendable(key));
        c.note_unnamed(key, first);
        assert!(!c.sendable(key), "сверка, начатая до снятия, не действует");
    }
}
