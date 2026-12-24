//! Файл: venues/bsc_dex/send/ready_again.rs
//! Что делает: решение 634 — каналы отмены после записи настройки или секрета. Канал сети с профилем (Ethereum, Base) помнит
//! номера настроек и секретов, при которых подготовлен, и сделку после их смены не отправляет: адрес или ключ мог смениться.
//! Для отмены это правило гибельно: номер общий на все настройки, и любая запись за время ожидания блока срывала все отмены
//! транзакции. Поэтому перед отменой каналы готовятся заново из свежих настроек. Не вышло (канал выключен, ключ закрыт) —
//! прежним каналом, если его channel.url тот же или очищен; адрес сменился на негодный или у площадки другая сеть — канала нет.
//! Сверка сети адреса и хеша ответа — прежние (send/ready.rs post). Это чтение настроек после отправки — исключение из
//! решения 398 (docs/TASKS.md): незаданная настройка отмену не срывает.
//! У каналов без профиля сети (BSC) номеров нет: for_cancel отдаёт прежние каналы как есть.
//! Кто вызывает: send/ready.rs (Stamp, stale), send/cancel.rs (for_cancel). От чего зависит: ready.rs, gas_mode.rs, secrets.
//! Настройки: через prepare — channel.* [канал], dex.chain [площадка DEX].

use std::borrow::Cow;

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::settings::scope::Scope;

use super::super::super::ctx::Ctx;
use super::super::gas_mode::endpoint_chain;
use super::{Ready, prepare};

/// При каких настройках подготовлен канал сети с профилем.
#[derive(Debug, Clone, Copy)]
pub(super) struct Stamp {
    settings: u64,
    secrets: u64,
    chain: u64,
    /// Подготовлен для отмены: номера больше не сверяются.
    held: bool,
}

impl Stamp {
    /// Номера сейчас. Принимает: окружение, chainId площадки. Ошибок нет.
    pub(super) fn now(ctx: &Ctx, chain: u64) -> Self {
        Self { settings: ctx.settings.generation(), secrets: crate::secrets::vault::generation(), chain, held: false }
    }
}

impl Ready {
    /// Сменились ли настройки или секреты после подготовки. Канал отмены и канал без профиля сети — никогда. Ошибок нет.
    pub(super) fn stale(&self, ctx: &Ctx) -> bool {
        self.endpoint_config.is_some_and(|s| {
            let now = Stamp::now(ctx, s.chain);
            !s.held && (s.settings, s.secrets) != (now.settings, now.secrets)
        })
    }

    /// Тот же канал для отмены. Ошибок нет.
    fn held(mut self) -> Self {
        if let Some(s) = &mut self.endpoint_config {
            s.held = true;
        }
        self
    }

    /// Канал отмены на сейчас (см. шапку). None — отменять через него нельзя. Ошибок нет.
    fn again(&self, ctx: &Ctx) -> Option<Self> {
        // Отмена подписана для прежней сети.
        if endpoint_chain(ctx) != self.endpoint_config.map(|s| s.chain) {
            return None;
        }
        if !self.stale(ctx) {
            return Some(self.clone().held());
        }
        if let Ok(new) = prepare(ctx, self.ch) {
            return Some(new.held());
        }
        let url = ctx.settings.text_in("channel.url", &Scope::Channel(self.ch.id.to_string()));
        // Адрес очистили — прежний: сеть его уже сверена, а отмена — перевод 0 себе.
        let same = match url {
            Ok(u) => u == *self.template,
            Err(_) => true,
        };
        same.then(|| self.clone().held())
    }
}

/// Каналы для отмены (см. шапку). Принимает: окружение, каналы, выбранные до отправки исходной. Ошибки: NotConfigured —
/// ни через один канал отменять нельзя; отмена не подписана и не отправлена.
pub fn for_cancel<'a>(ctx: &Ctx, old: &'a [Ready]) -> GatewayResult<Cow<'a, [Ready]>> {
    if old.iter().all(|r| r.endpoint_config.is_none()) {
        return Ok(Cow::Borrowed(old));
    }
    let now: Vec<Ready> = old.iter().filter_map(|r| r.again(ctx)).collect();
    if now.is_empty() {
        let why = "Каналы отмены не готовы: после отправки сменились адрес канала или сеть площадки (channel.url, dex.evm_chain_id)";
        return Err(ctx.err(ErrorCode::NotConfigured, why));
    }
    Ok(Cow::Owned(now))
}
