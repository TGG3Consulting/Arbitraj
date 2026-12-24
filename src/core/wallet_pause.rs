//! Файл: core/wallet_pause.rs
//! Что делает: пауза КОШЕЛЬКА DEX (решение 230, Тигран 08.11.2026). До решения расхождение сверки одного кошелька
//! ставило паузу всей площадке DEX (bsc_dex, решение 221) — останавливались все кошельки. Теперь сверка ставит паузу
//! только этому кошельку (w1..w7): Risk.wallet_paused (id → WalletPause). Действует так:
//! - новые направления и сделки, которые пойдут этим кошельком (маппинг биржи → кошелёк, решение 132; DEX ↔ DEX —
//!   кошелёк строки «DEX ↔ DEX»), не начинаются: risk::can_open (предпроверка сделки, циклы DEX ↔ DEX) — отказ с
//!   причиной; остальные кошельки торгуют; идущие сделки доводятся до конца;
//! - перегон (relay.rs): DEX, куда монета пошла бы этим кошельком, — не цель; монета на кошельке на паузе — перегона с
//!   него нет, продажа на месте (как у паузы площадки, решение 220 В);
//! - снятие: сама — reconcile_wallet.rs (ledger.reconcile_confirm_rounds чистых кругов этого кошелька, как 221б);
//!   вручную — «Снять паузу» кошелька (POST /api/control/wallet/{id}/resume → Core::resume_wallet), журнал
//!   core.control с именем кошелька.
//!
//! Аудит Base/Ethereum (28.11.2026): кошелёк один на все сети (решение 432) — пауза по паре (площадка DEX, кошелёк):
//! расхождение на Base не останавливает этот кошелёк на BSC, чистый круг одной сети не снимает паузу другой. Ключ
//! записи (key): у площадки DEX сети по умолчанию — id кошелька, как раньше; у другой — «id@сеть» (правило решения 430;
//! паузы только в памяти — переносить нечего). Тот же ключ — в «Снять паузу» (экран, Telegram).
//! Решение 496: второй вид паузы кошелька — «исход транзакции неизвестен» (wallet_outcome.rs, Risk.wallet_outcome):
//! хранится отдельно, старше сверки; решение 618 — «квитанция зачисления не разобрана» (wallet_unread.rs) в той же карте; новые сделки кошельком не начинаются, кошелёк не цель перегона (paused_target);
//! перегона С кошелька на этой паузе тоже нет (paused_at — продажа на месте, как при паузе площадки до решения 496). «Снять паузу» снимает показанный вид.
//! Решение 638-2: причина «откаты циклов подряд» (cycle_errors.rs) — только для кругов: отказа сделкам с биржами и запрета перегона
//! она не даёт (wallet_causes::seen). Решение 638-4: снятие паузы обнуляет счёт откатов кругов этого кошелька.
//! Кто вызывает: risk.rs (can_open), relay.rs, reconcile_wallet.rs, api/core_api.rs (resume_wallet), commands_control.rs
//! (resume_wallet — кнопка Telegram «Снять паузу кошелька», ManualAction::ResumeWallet).
//! От чего зависит: engine.rs, risk.rs, dex_account.rs, trade_ops.rs (вид площадки), deal.rs.
//! Настройки: нет.

use serde::Serialize;

use crate::core::types::{DexAccountId, VenueId};
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::{Core, lk};

/// Пауза кошелька: имя (на момент постановки), площадка DEX, причина, id кошелька (аудит Base/Ethereum: ключ записи —
/// пара площадки и кошелька, key).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WalletPause {
    pub name: String,
    pub venue: String,
    pub why: String,
    pub wallet: String,
}

/// Что делает: ключ паузы кошелька на площадке DEX (см. шапку). Принимает: ядро, площадку DEX, id кошелька.
/// Возвращает: id кошелька у сети по умолчанию; «id@сеть» у другой; сеть площадки не прочитать — «id@площадка».
/// Ошибок нет.
pub fn key(core: &Core, dex: &VenueId, wallet: &str) -> String {
    match super::chain::tag_of_dex(core, dex) {
        Ok(None) => wallet.to_string(),
        Ok(Some(c)) => format!("{wallet}@{}", c.0),
        Err(_) => format!("{wallet}@{}", dex.0),
    }
}

impl WalletPause {
    /// Подпись кошелька для человека: «кошелёк «имя»». Ошибок нет.
    pub fn who(&self) -> String {
        format!("кошелёк «{}»", self.name)
    }

    /// Причина отказа новой сделки этим кошельком. Ошибок нет.
    pub fn refusal(&self) -> String {
        format!("{} ({}) на паузе: {}", self.who(), self.venue, self.why)
    }
}

/// Пауза кошелька на площадке DEX, если стоит. Принимает: ядро, площадку DEX, счёт (None — не DEX). Возвращает: копию
/// паузы. Ошибок нет.
pub fn paused(core: &Core, dex: &VenueId, acc: Option<&DexAccountId>) -> Option<WalletPause> {
    let k = key(core, dex, &acc?.0);
    lk(&core.inner.risk).wallet_paused.get(&k).cloned()
}

/// Решение 496: кошелёк как ЦЕЛЬ перегона — пауза «исход транзакции неизвестен» (wallet_outcome.rs) или пауза
/// сверки. Принимает: ядро, площадку DEX, счёт (None — не DEX). Возвращает: копию паузы (старший вид). Ошибок нет.
pub fn paused_target(
    core: &Core,
    dex: &VenueId,
    acc: Option<&DexAccountId>,
) -> Option<WalletPause> {
    let k = key(core, dex, &acc?.0);
    let r = lk(&core.inner.risk);
    r.wallet_outcome
        .get(&k)
        .map(|o| o.pause.clone())
        .or_else(|| super::wallet_causes::seen(r.wallet_paused.get(&k)?, false))
}

/// Монета сделки лежит на кошельке DEX на паузе (relay.rs: перегона с него нет). Принимает: ядро, сделку.
/// Возвращает: пауза кошелька или None (площадка сделки не DEX, счёта нет, паузы нет). Ошибок нет.
pub fn paused_at(core: &Core, deal: &Deal) -> Option<WalletPause> {
    if super::trade_ops::kind(core, &deal.at).ok()? != VenueKind::Dex {
        return None;
    }
    let acc = super::dex_account::of(core, deal).ok().flatten();
    // Аудит кода (С4): пауза кошелька «исход неизвестен» запрещает перегон с него так же, как раньше его запрещала
    // пауза площадки по неясному исходу (защита не уменьшается).
    paused_target(core, &deal.at, acc.as_ref())
}

impl Core {
    /// «Снять паузу» кошелька (интерфейс). Принимает: ключ паузы (key: id кошелька или «id@сеть»). Возвращает: true — пауза стояла и снята; журнал
    /// core.control с именем кошелька. Ошибок нет.
    pub async fn resume_wallet(&self, id: &str) -> bool {
        // Решение 496: снимается только показанный (старший) вид — «исход неизвестен»; пауза сверки, если стоит,
        // остаётся. Записи «исход неизвестен» нет — снимается сверка, как раньше.
        let p = {
            let mut r = lk(&self.inner.risk);
            match r.wallet_outcome.remove(id) {
                Some(o) => Some(o.pause),
                None => {
                    super::wallet_unread::forget(&mut r, id);
                    r.wallet_paused.remove(id)
                }
            }
        };
        let Some(p) = p else {
            return false;
        };
        super::cycle_errors::forget(self, id);
        super::risk::publish(self);
        let text = format!("Пауза {} снята вручную (была: {})", p.who(), p.why);
        self.inner
            .deps
            .log(Level::Info, "core.control", Some(&p.venue), &text, None)
            .await;
        true
    }
}

#[cfg(test)]
mod tests {
    /// Аудит Base/Ethereum: один кошелёк на двух площадках DEX — две разные паузы; у сети по умолчанию ключ прежний.
    #[tokio::test]
    async fn pause_key_is_per_dex_venue() {
        use crate::core::engine::wr;
        use crate::core::types::{DexAccountId, VenueId};
        use crate::gateway::contract::VenueKind;
        use crate::settings::value::Scope;
        use serde_json::json;
        let path = std::env::temp_dir().join(format!(
            "arb-wallet-pause-key-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir_all(&path).unwrap();
        let core = crate::core::test_core::open(&path).await;
        let s = core.inner.deps.settings.clone();
        for (name, scope, value) in [
            ("dex.chain", Scope::Venue("bsc_dex".into()), json!("bsc")),
            ("dex.chain", Scope::Venue("base_dex".into()), json!("base")),
            ("dex.default_chain", Scope::Global, json!("bsc")),
        ] {
            s.set(name, scope, Some(value), "тест").await.unwrap();
        }
        *wr(&core.inner.kinds) = vec![
            (VenueId("bsc_dex".into()), VenueKind::Dex),
            (VenueId("base_dex".into()), VenueKind::Dex),
        ];
        let (bsc, base) = (VenueId("bsc_dex".into()), VenueId("base_dex".into()));
        assert_eq!(super::key(&core, &bsc, "w1"), "w1");
        assert_eq!(super::key(&core, &base, "w1"), "w1@base");
        crate::core::engine::lk(&core.inner.risk)
            .wallet_paused
            .insert(
                "w1@base".into(),
                super::WalletPause {
                    name: "Основной".into(),
                    venue: "base_dex".into(),
                    why: "сверка".into(),
                    wallet: "w1".into(),
                },
            );
        let acc = DexAccountId("w1".into());
        assert!(super::paused(&core, &base, Some(&acc)).is_some());
        assert!(super::paused(&core, &bsc, Some(&acc)).is_none());
        assert!(core.resume_wallet("w1@base").await);
        assert!(super::paused(&core, &base, Some(&acc)).is_none());
    }
}
