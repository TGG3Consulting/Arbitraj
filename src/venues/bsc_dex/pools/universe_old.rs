//! Файл: venues/bsc_dex/pools/universe_old.rs
//! Что делает: решение 616 (правка 616-2 критики) — обход старых пулов (universe_import.rs) идёт часами, поэтому он —
//! своя задача службы рядом с проходом волн (universe.rs passes), со своим повтором; волны его не ждут:
//! - очередь хода Turn: первый проход волн впереди (от него курсы хабов — без них обход не оценить); пустой кусок
//!   (повторная оценка не оценённых, universe_live.rs) обход шлёт, когда проход волн не идёт, — чужие не оценённые
//!   раньше срока не спят (universe_island.rs);
//! - pause — общая для волн и обхода: следующий проход — по изменению настроек, после сбоя — и через
//!   dex.verify_retry_s. Подписку вызывающий создаёт ДО прохода: изменение во время прохода не теряется.
//!
//! Кто вызывает: pools/universe.rs.
//! От чего зависит: ctx.rs, settings_wait.rs, node/rpc.rs, pools/{universe_import, universe_waves, universe_wave2}.rs.
//! Настройки: dex.verify_retry_s [площадка DEX]; через universe_import.rs — dex.position_manager.

use std::time::Duration;

use tokio::sync::{Mutex, Notify, mpsc};

use crate::gateway::errors::GatewayResult;
use crate::settings::live::Watch;

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::super::settings_wait;
use super::universe_import;
use super::universe_store::UniPool;
use super::universe_wave2::Fails;
use super::universe_waves::Cfg;

/// Очередь хода (Universe.turn): держит проход волн; обход и universe_unrated.rs берут её только на пустой кусок.
pub type Turn = Mutex<()>;

/// Обход старых пулов, пока служба работает (см. шапку). Принимает: окружение служб, вселенную, настройки прохода, канал
/// найденного и толчок циклов, очередь хода (занята первым проходом волн). Возвращает: рассылка настроек закрыта.
/// Ошибок нет (сбой вида — в журнал и в состояние службы).
pub async fn run(ctx: &Ctx, u: &Universe, cfg: &Cfg, (tx, kick): (&mpsc::Sender<Vec<UniPool>>, &Notify), turn: &Turn) {
    drop(turn.lock().await);
    loop {
        let mut w = settings_wait::watch(ctx);
        let failed = once(ctx, u, cfg, (tx, kick)).await.is_err();
        {
            let _turn = turn.lock().await;
            let _ = tx.send(Vec::new()).await;
        }
        if !pause(ctx, &mut w, failed).await {
            return;
        }
    }
}

/// Один обход. Ошибки: узел, база — место сохранено; причина — уже в журнале или в состоянии службы.
async fn once(ctx: &Ctx, u: &Universe, cfg: &Cfg, (tx, kick): (&mpsc::Sender<Vec<UniPool>>, &Notify)) -> GatewayResult<()> {
    let mut fails = Fails::default();
    let mut head = 0;
    if universe_import::off(ctx).is_none() {
        let got = super::super::node::rpc::call::<alloy_primitives::U64>(ctx, "eth_blockNumber", serde_json::json!([])).await;
        head = match got {
            Ok(h) => h.to(),
            Err(e) => {
                fails.note(ctx, "старые пулы", e.clone()).await;
                return Err(e);
            }
        };
    }
    universe_import::run(ctx, u, cfg, head, (tx, kick), &mut fails).await;
    fails.0.map_or(Ok(()), Err)
}

/// Ждёт следующего прохода: изменение настроек (пачка — одно), после сбоя (`failed`) — и dex.verify_retry_s. `w` создана
/// до прохода. Возвращает: false — рассылка настроек закрыта. Ошибок нет.
pub(super) async fn pause(ctx: &Ctx, w: &mut Watch, failed: bool) -> bool {
    let retry = ctx.int("dex.verify_retry_s").ok().filter(|_| failed);
    tokio::select! {
        c = w.next() => match c {
            None => return false,
            Some(c) => {
                settings_wait::drain(c, w);
            }
        },
        _ = async {
            match retry {
                Some(s) => tokio::time::sleep(Duration::from_secs(s)).await,
                None => std::future::pending::<()>().await,
            }
        } => {}
    }
    true
}
