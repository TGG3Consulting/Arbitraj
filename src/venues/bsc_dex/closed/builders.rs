//! Файл: venues/bsc_dex/closed/builders.rs
//! Что делает: решение 627 — строители блоков Ethereum, принимающие бандл без ключа: описание по их документации, готовность
//! по настройкам и узнавание строителя по блоку (поле extraData). Документация открыта 24.12.2026; подписи блоков сняты с
//! 300 блоков за 10 часов 24.12.2026 (эти пять — 263 блока из 300).
//! Кто вызывает: closed/{path, bundle, guard}.rs, venue.rs. От чего зависит: ctx.rs, send/gas_mode.rs, core/types (SendChannelInfo).
//! Настройки: channel.enabled, channel.url, channel.http_timeout_ms [строитель]; send.private_miss_max, send.private_miss_pause_s [площадка].

use crate::core::types::{SendChannelInfo, SendMethod};
use crate::settings::closed_channels;
use crate::settings::scope::Scope;

use super::super::ctx::Ctx;
use super::super::send::gas_mode;
use super::path::Purpose;

/// chainId Ethereum — https://eips.ethereum.org/EIPS/eip-155 .
const CHAIN: u64 = 1;

/// Без них закрытого пути нет: предел невходов подряд и пауза после него (closed/stop.rs, core/cycle_pause.rs).
const LIMITS: [&str; 2] = ["send.private_miss_max", "send.private_miss_pause_s"];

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
        self.ready(ctx, s)
    }

    /// Включённый строитель: адрес, срок запроса, пределы невходов. Ошибки: причина словами.
    fn ready(&'static self, ctx: &Ctx, s: Scope) -> Result<Lane, String> {
        let url = ctx.settings.text_in("channel.url", &s).map_err(|e| e.message)?;
        // Без предела невходов тот же обмен уходил бы снова и снова и держал очередь кошелька, а продажи ждали бы.
        let unset: Vec<&str> = LIMITS.into_iter().filter(|name| ctx.int(name).is_err()).collect();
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
        };
        match way.enabled {
            Some(true) if !off => self.ready(ctx, s),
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
mod tests {
    use super::*;

    /// Ядро узнаёт закрытые каналы по тому же списку (settings/closed_channels.rs).
    #[test]
    fn core_knows_the_same_channels() {
        assert_eq!(ALL.each_ref().map(|b| b.id), crate::settings::closed_channels::IDS);
    }

    /// Правило «перед ордером — ни одной новой операции» (решение 667): выбор строителя для покупки читает настройки столько же раз,
    /// сколько lane, — а он тот же, что стоял на пути покупки до 667. Проверено при каждом состоянии строителя.
    #[tokio::test]
    async fn a_purchase_reads_no_more_settings_than_before() {
        use crate::settings::snapshot::reads::during;
        use serde_json::json;
        let c = crate::venues::bsc_dex::settings_epoch::tests::ctx("builder-reads").await;
        let (b, venue) = (&ALL[0], Scope::Venue(c.place.id.into()));
        let own = || Scope::Channel(b.id.into());
        let same = |ready: [bool; 3], step: &str| {
            let (was, old) = during(|| b.lane(&c));
            for (p, ready) in [Purpose::Buy, Purpose::Cycle].into_iter().zip(&ready[1..]) {
                let (now, got) = during(|| b.lane_for(&c, p));
                assert!(now <= was, "{step}, {p:?}: чтений {now}, было {was}");
                assert_eq!(got.is_ok(), *ready, "{step}, {p:?}");
            }
            assert_eq!(old.is_ok(), ready[0], "{step}");
        };
        let set = async |name: &str, scope: Scope, v: serde_json::Value| {
            c.settings.set(name, scope, Some(v), "тест").await.unwrap();
        };
        same([false; 3], "не задан");
        set("channel.enabled", own(), json!(true)).await;
        same([false; 3], "без пределов");
        set("channel.url", own(), json!("https://rpc.titanbuilder.xyz")).await;
        for name in LIMITS {
            set(name, venue.clone(), json!(3)).await;
        }
        same([true; 3], "готов");
        set("channel.off_for_cycles", own(), json!(true)).await;
        same([true, true, false], "выключен для кругов");
        set("channel.off_for_buys", own(), json!(true)).await;
        set("channel.off_for_cycles", own(), json!(false)).await;
        same([true, false, true], "выключен для покупок");
        c.settings.set("channel.off_for_buys", own(), None, "тест").await.unwrap();
        same([true; 3], "отметка очищена");
        set("channel.enabled", own(), json!(false)).await;
        same([false; 3], "выключен человеком");
    }

    /// extraData блоков Ethereum, снятые 24.12.2026.
    #[test]
    fn builder_is_known_by_its_block() {
        for (extra, id) in [
            ("Titan (titanbuilder.xyz)", Some("eth_titan")),
            ("BuilderNet", Some("eth_buildernet")),
            ("✨ Quasar (quasar.win) ✨", Some("eth_quasar")),
            ("Eureka (eurekabuilder.xyz)", Some("eth_eureka")),
            ("bombora.build 🌊", Some("eth_bombora")),
            ("Zeus (zeusbuilder.xyz)", None),
            ("reth/v2.11.0/linux", None),
            ("", None),
        ] {
            assert_eq!(of_block(extra.as_bytes()).map(|b| b.id), id, "{extra}");
        }
    }
}
