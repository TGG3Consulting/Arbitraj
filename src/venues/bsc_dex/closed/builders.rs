//! Файл: venues/bsc_dex/closed/builders.rs
//! Что делает: решение 627 — строители блоков Ethereum, принимающие бандл без ключа: описание по их документации, готовность
//! по настройкам и узнавание строителя по блоку (поле extraData). Документация открыта 24.12.2026; подписи блоков сняты с
//! 300 блоков за 10 часов 24.12.2026 (эти пять — 263 блока из 300).
//! Кто вызывает: closed/{path, bundle, guard}.rs, venue.rs. От чего зависит: ctx.rs, send/gas_mode.rs, core/types (SendChannelInfo).
//! Настройки: channel.enabled, channel.url, channel.http_timeout_ms [строитель]; send.private_miss_max, send.private_miss_pause_s [площадка].

use crate::core::types::{SendChannelInfo, SendMethod};
use crate::settings::closed_channels::{self, LIMITS};
use crate::settings::scope::Scope;

use super::super::ctx::Ctx;
use super::super::send::gas_mode;
use super::path::Purpose;

/// chainId Ethereum — https://eips.ethereum.org/EIPS/eip-155 .
const CHAIN: u64 = 1;

/// Строитель блоков.
#[derive(Debug)]
pub struct Builder {
    /// Id области настроек «канал».
    pub id: &'static str,
    pub title: &'static str,
    /// Подписывать запрос заголовком X-Flashbots-Signature: BuilderNet требует, Quasar ставит в очередь выше.
    pub sign: bool,
    /// Чем строитель подписывает свои блоки (extraData, строчными).
    pub mark: &'static str,
    pub docs: &'static str,
}

/// Все строители. Порядок — как на экране «Каналы отправки».
pub static ALL: [Builder; 5] = [
    Builder { id: "eth_titan", title: "Titan (бандл на точный блок)", sign: false, mark: "titanbuilder", docs: "https://docs.titanbuilder.xyz/api/eth_sendbundle" },
    Builder { id: "eth_buildernet", title: "BuilderNet (бандл на точный блок)", sign: true, mark: "buildernet", docs: "https://buildernet.org/docs/api" },
    Builder { id: "eth_quasar", title: "Quasar (бандл на точный блок)", sign: true, mark: "quasar", docs: "https://docs.quasar.win/api/eth_sendbundle" },
    Builder { id: "eth_eureka", title: "Eureka (бандл на точный блок)", sign: false, mark: "eurekabuilder", docs: "https://docs.eurekalabs.xyz/order-flow/api/eth_sendbundle" },
    Builder { id: "eth_bombora", title: "bombora (бандл на точный блок)", sign: false, mark: "bombora", docs: "https://bombora.build/docs/eth-sendBundle" },
];

/// Строитель, готовый принять бандл: адрес и срок запроса прочитаны до отправки.
#[derive(Debug, Clone)]
pub struct Lane {
    pub builder: &'static Builder,
    pub url: String,
    /// channel.http_timeout_ms; None — общий http.timeout_ms.
    pub http_ms: Option<u64>,
}

impl Builder {
    /// Готов ли строитель. Возвращает: полосу или причину словами. Ошибок нет.
    pub fn lane(&'static self, ctx: &Ctx) -> Result<Lane, String> {
        let s = Scope::Channel(self.id.into());
        match ctx.settings.flag_in("channel.enabled", &s) {
            Ok(true) => {}
            Ok(false) => return Err("Канал выключен (channel.enabled)".into()),
            Err(e) => return Err(e.message),
        }
        self.ready(ctx, s, true)
    }

    /// Включённый строитель: адрес, срок запроса и, если `limits`, пределы невходов. Ошибки: причина словами.
    fn ready(&'static self, ctx: &Ctx, s: Scope, limits: bool) -> Result<Lane, String> {
        let url = ctx.settings.text_in("channel.url", &s).map_err(|e| e.message)?;
        // Без предела невходов та же покупка уходила бы снова и снова и держала очередь кошелька, а продажи ждали бы. Самой продаже
        // предел покупок не указ (решение 670).
        let unset: Vec<&str> = LIMITS.into_iter().filter(|name| limits && ctx.int(name).is_err()).collect();
        if !unset.is_empty() {
            return Err(format!("Закрытая отправка не готова: у площадки {} задайте {}", ctx.place.id, unset.join(" и ")));
        }
        Ok(Lane { builder: self, url, http_ms: ctx.settings.integer_in("channel.http_timeout_ms", &s).ok() })
    }

    /// Готов ли строитель для цели: то же, что lane, но выключенный защитой именно для неё не готов (решение 667). Чтений
    /// настроек столько же: вместо channel.enabled — заранее посчитанное closed_channels::way. Ошибок нет.
    pub fn lane_for(&'static self, ctx: &Ctx, purpose: Purpose) -> Result<Lane, String> {
        let s = Scope::Channel(self.id.into());
        let way = closed_channels::way(&ctx.settings, &s);
        let off = match purpose {
            Purpose::Buy => way.off_for_buys,
            Purpose::Cycle => way.off_for_cycles,
            Purpose::Sell => way.off_for_sells,
        };
        match way.enabled {
            Some(true) if !off => self.ready(ctx, s, purpose != Purpose::Sell),
            Some(true) => Err(format!("Канал выключен {} защитой от отката ({})", purpose.words(), purpose.off())),
            _ => Err("Канал выключен (channel.enabled)".into()),
        }
    }

    /// Описание для ядра и интерфейса. Ошибок нет.
    pub fn info(&self) -> SendChannelInfo {
        SendChannelInfo {
            id: self.id.into(),
            title: self.title.into(),
            methods: vec![SendMethod::Bundle],
            private: true,
            tips: false,
            secret: None,
            docs: vec![self.docs.into()],
            sequencer: false,
        }
    }
}

/// Есть ли у площадки закрытый путь: только сеть Ethereum. Ошибок нет.
pub fn here(ctx: &Ctx) -> bool {
    gas_mode::endpoint_chain(ctx) == Some(CHAIN)
}

/// Описания строителей площадки для экрана «Каналы отправки»; у других сетей — пусто. Ошибок нет.
pub fn infos(ctx: &Ctx) -> Vec<SendChannelInfo> {
    if here(ctx) { ALL.iter().map(Builder::info).collect() } else { Vec::new() }
}

/// Строитель площадки по id. Ошибок нет.
pub fn find(ctx: &Ctx, id: &str) -> Option<&'static Builder> {
    ALL.iter().find(|b| b.id == id && here(ctx))
}

/// Чей это блок. Принимает: extraData блока. Возвращает: None — не наш строитель. Ошибок нет.
pub fn of_block(extra: &[u8]) -> Option<&'static Builder> {
    let text = String::from_utf8_lossy(extra).to_lowercase();
    ALL.iter().find(|b| text.contains(b.mark))
}

#[cfg(test)]
#[path = "builders_tests.rs"]
mod tests;
