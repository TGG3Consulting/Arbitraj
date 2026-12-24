//! Файл: venues/bsc_dex/venue_executor.rs
//! Что делает: решение 579, этап 2 (проект рев.6, заметки судьи — nocex/design.md §5; таблица cc 4, Н6, Р3-Н3) —
//! оценка и развёртывание исполнителя ArbExecutor (Venue::dex_executor_quote / dex_executor_deploy, venue.rs — вызовы):
//! - `executor_quote_market`, `executor_deploy_market` — прежние тела venue.rs дословно (сторож Т8 сравнивает текст тел
//!   с 2eb9826af: tests/data/nocex_579/live_bsc_fn_sha256.txt) — рыночные quoting / env, как до 579;
//! - `executor_quote_place`, `executor_deploy_place` — режим Площадки (П, рынка нет) и передача П → Р: котировка и
//!   окружение циклов (cycle_parts.rs cycle_way: вселенная — курс газа в USD-монете сети по её пулам; голова окружения
//!   цикла). Режим — зеркало Parts.place (AtomicU8, без ожидания Subs.change — Р3-Н3).
//!
//! - `executor_classes_market` (решение 579, этап 4, cc 12) — прежнее тело dex_executor_classes дословно (сторож Т8); в П —
//!   Parts::executor_classes_place (venue_screen.rs, пулы вселенной).
//!
//! Отдельный файл: venue.rs больше 200 строк — в нём только вызов.
//! Кто вызывает: venue.rs.
//! От чего зависит: exec/executor/deploy.rs, parts.rs, cycle_parts.rs.
//! Настройки: через вызываемые — dex.executor_deploy_version, dex.native_wrapped, send.*.

use crate::core::types::{ExecutorDeployQuote, ExecutorDeployed};
use crate::gateway::errors::GatewayResult;
use crate::gateway::urgency::{Urgency as Class, scope};

use super::BscDex;
use super::exec;

impl BscDex {
    /// Решение 579, этап 4 (cc 12): классы шага исполнителя — прежнее тело venue.rs dex_executor_classes дословно (сторож
    /// Т8), рыночный реестр; в П — Parts::executor_classes_place (venue_screen.rs). Ошибок нет.
    pub(super) fn executor_classes_market(&self) -> Vec<crate::core::types::ExecutorClassProof> {
        exec::executor::pass_view::proofs(&self.p.ctx, &self.p.registry)
    }

    /// Что делает: оценка развёртывания исполнителя — прежний путь (рынок). Ошибки: ключ кошелька, каналы, узел.
    pub(super) async fn executor_quote_market(&self) -> GatewayResult<ExecutorDeployQuote> {
        // Решение 132: исполнитель разворачивается кошельком, у которого нажата кнопка.
        self.p.ctx.bound()?;
        let (q, env) = (self.p.quoting(), self.p.env());
        scope(Class::Check, exec::executor::deploy::quote(&q, &env)).await
    }

    /// Что делает: развёртывание исполнителя по подтверждению — прежний путь (рынок). Ошибки: QuoteMismatch, ключ,
    /// каналы, узел.
    pub(super) async fn executor_deploy_market(
        &self,
        sha256: String,
        wnative: alloy_primitives::Address,
    ) -> GatewayResult<ExecutorDeployed> {
        self.p.ctx.bound()?;
        let (q, env) = (self.p.quoting(), self.p.env());
        let run = exec::executor::deploy::deploy(&q, &env, &self.p.nonces, (&sha256, wnative));
        scope(Class::Trade, run).await
    }

    /// Что делает: оценка развёртывания исполнителя в П (см. шапку). Ошибки: кошелёк не выбран, NotConfigured (вселенная
    /// не идёт), StaleData (передача), ключ, каналы, узел.
    pub(super) async fn executor_quote_place(&self) -> GatewayResult<ExecutorDeployQuote> {
        self.p.ctx.bound()?;
        let (q, env) = self.p.cycle_way()?;
        scope(Class::Check, exec::executor::deploy::quote(&q, &env)).await
    }

    /// Что делает: развёртывание исполнителя в П по подтверждению. Ошибки: как executor_quote_place и QuoteMismatch.
    pub(super) async fn executor_deploy_place(
        &self,
        sha256: String,
        wnative: alloy_primitives::Address,
    ) -> GatewayResult<ExecutorDeployed> {
        self.p.ctx.bound()?;
        let (q, env) = self.p.cycle_way()?;
        let run = exec::executor::deploy::deploy(&q, &env, &self.p.nonces, (&sha256, wnative));
        scope(Class::Trade, run).await
    }

    /// Решение 622 (Н9: venue.rs нетто ≤ 0) — хвост check_executor дословно: кошелёк строки «Пробы и сигналы» сверен и
    /// годен для обёртки — внеочередная перепроверка её монеты (ревью 272, Б3). Принимает: итог проверки, запись кошелька.
    /// Ошибок нет.
    pub(super) async fn probe_wallet_checked(&self, ok: bool, w: &crate::settings::accounts::Wallet) {
        let ctx = &self.p.ctx;
        let probe_row = ctx
            .settings
            .accounts()
            .row_at(crate::settings::accounts::ROW_PROBE, ctx.place.id); // решение 540: «пробы» сети
        if ok
            && probe_row.as_deref() == Some(w.id.as_str())
            && exec::executor::native_capable(ctx)
            && let Some((ticker, wbnb)) = exec::native::wrapped(ctx)
        {
            self.p.wake.coins(&[wbnb]);
            let text = format!(
                "исполнитель кошелька проб «{}» сверен (v2 / v3, обёртка = dex.native_wrapped) — внеочередная перепроверка {ticker}: \
                 газ обёртки через исполнитель перемеряется пробой пулов",
                w.name
            );
            ctx.log(
                crate::storage::journal::Level::Info,
                "dex.native_probe",
                text,
                None,
            )
            .await;
        }
    }
}
