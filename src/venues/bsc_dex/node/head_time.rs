//! Файл: venues/bsc_dex/node/head_time.rs
//! Что делает: чтение времени блока (eth_getBlockByNumber) в кэш голов сети — вынесено из node/heads.rs; решение 630 —
//! чтение, начатое расчётом (Heads::at), брошенный расчёт не прерывает (node/kept_read.rs).
//! Кто вызывает: node/heads.rs (at, time_since).
//! От чего зависит: node/{heads, head_age, kept_read}.rs.
//! Настройки: нет.

use std::future::Future;

use tokio::sync::OwnedMutexGuard;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::heads::Heads;
use super::kept_read;

impl Heads {
    /// Обновляет кэш времени блока с узла (eth_getBlockByNumber). Держится под flight — один запрос на всех.
    /// Принимает: окружение, номер блока. Возвращает: (номер, время Unix). Ошибки: узел; BadResponse (нет блока/timestamp).
    pub(super) async fn fetch_time(&self, ctx: &Ctx, number: u64) -> GatewayResult<(u64, u64)> {
        let t = super::head_age::fetch(ctx, number, true).await?;
        self.remember_time(number, t);
        Ok((number, t.secs))
    }

    /// fetch_time, которое держит замок flight до записи в кэш, даже если расчёт брошен. Принимает: замок, номер блока.
    /// Ошибки: как fetch_time.
    pub(super) fn time_kept(
        &self,
        ctx: &Ctx,
        one: OwnedMutexGuard<()>,
        number: u64,
    ) -> impl Future<Output = GatewayResult<(u64, u64)>> {
        let (me, c) = (self.clone(), ctx.clone());
        kept_read::kept(ctx, async move {
            let _one = one;
            me.fetch_time(&c, number).await
        })
    }
}
