//! Роли с проверенным байткодом и два обработчика обмена в хранилище CrocSwapDex на каноническом блоке.
use super::{ICroc, bad, format::{FLAG_CROSS_CALLPATH, SWAP_CALLPATH, proxy_slot}};
use crate::{
    gateway::errors::{ErrorCode, GatewayError, GatewayResult},
    venues::bsc_dex::{ctx::Ctx, node::call, pools::{
        balancer_v1::{data, views}, deployment_at_head::Cache, families::Family, solidly_classic_factory::plain,
    }},
};
use alloy_primitives::{Address, B256, U256};
use serde_json::Value;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Roles {
    pub dex: Address,
    pub query: Address,
    pub impact: Address,
    pub hot: Address,
    pub knockout: Address,
    pub hashes: [B256; 5],
}
fn roles(ctx: &Ctx, f: &Family) -> GatewayResult<Roles> {
    let mut rows: [Option<(Address, B256)>; 5] = [None; 5];
    for row in ctx.dex_list("dex.ambient_roles", f.id)? {
        let fields: Vec<_> = row.split_whitespace().collect();
        let [name, a, h] = fields.as_slice() else {
            return Err(bad(ctx));
        };
        let i = ["dex", "query", "impact", "hot", "knockout"]
            .iter()
            .position(|s| s == name)
            .ok_or_else(|| bad(ctx))?;
        let (a, h): (Address, B256) = (
            a.parse().map_err(|_| bad(ctx))?,
            h.parse().map_err(|_| bad(ctx))?,
        );
        if a.is_zero() || h.is_zero() || rows[i].replace((a, h)).is_some() {
            return Err(bad(ctx));
        }
    }
    let [Some(dex), Some(query), Some(impact), Some(hot), Some(ko)] = rows else {
        return Err(bad(ctx));
    };
    if dex.0 != ctx.dex_addr("dex.factory", f.id)?
        || query.0 != ctx.dex_addr("dex.ambient_query", f.id)?
        || impact.0 != ctx.dex_addr("dex.quoter", f.id)?
    {
        return Err(bad(ctx));
    }
    Ok(Roles {
        dex: dex.0,
        query: query.0,
        impact: impact.0,
        hot: hot.0,
        knockout: ko.0,
        hashes: [dex.1, query.1, impact.1, hot.1, ko.1],
    })
}
/// Начало причины «обмена на площадке нет» (pools/ambient_levels.rs ставит её пулу на экран).
const HALTED: &str = "Ambient: обмен остановлен владельцем площадки";
/// Начало причины «обработчики обмена другие».
const CHANGED: &str = "Ambient: обработчики обмена площадки сменились";
/// Бит inSafeMode_ слота 0 CrocSwapDex (StorageLayout.sol: address, bool ×4 подряд; ProxyCaller.sol: при нём проходят
/// только пути 0 и 9999 — обмена нет).
const SAFE_MODE_BIT: usize = 184;

/// Причина остановки обмена из ошибки bind; None — ошибка о другом. Ошибок нет.
pub(crate) fn halted(e: &GatewayError) -> Option<&str> {
    (e.message.contains(HALTED) || e.message.contains(CHANGED)).then_some(e.message.as_str())
}

/// Почему обмена через проверенные обработчики нет: безопасный режим, обработчики сняты или другие. None — обмен идёт.
fn stopped(flags: U256, hot: U256, knockout: U256, r: &Roles) -> Option<String> {
    let own = "бот проверяет это каждым чтением пула и вернёт его сам";
    let at = |v: U256| Address::from_word(B256::from(v));
    if flags.bit(SAFE_MODE_BIT) {
        return Some(format!("{HALTED}: CrocSwapDex в безопасном режиме (readSlot(0), inSafeMode_); {own}"));
    }
    if hot.is_zero() || knockout.is_zero() {
        return Some(format!("{HALTED}: сняты обработчики обмена (readSlot({}), readSlot({}) = 0); {own}",
            proxy_slot(SWAP_CALLPATH), proxy_slot(FLAG_CROSS_CALLPATH)));
    }
    (at(hot) != r.hot || at(knockout) != r.knockout).then(|| {
        format!("{CHANGED} (hot {}, knockout {}) — сверьте их код и обновите \
                 dex.ambient_roles, перезапуск не нужен", at(hot), at(knockout))
    })
}
static CACHE: LazyLock<Cache<(), (B256, Roles)>> = LazyLock::new(Default::default);
pub(crate) async fn bind(ctx: &Ctx, f: &Family, at: &Value) -> GatewayResult<Roles> {
    let r = roles(ctx, f)?;
    let h = at["blockHash"]
        .as_str()
        .and_then(|v| v.parse().ok())
        .filter(|_| at["requireCanonical"] == true)
        .ok_or_else(|| bad(ctx))?;
    let cell = CACHE.at((h, r));
    cell.get_or_try_init(|| async {
        let calls = [
            data(r.query, ICroc::dex_Call {}),
            data(r.impact, ICroc::dex_Call {}),
            data(
                r.dex,
                ICroc::readSlotCall {
                    slot: proxy_slot(SWAP_CALLPATH),
                },
            ),
            data(
                r.dex,
                ICroc::readSlotCall {
                    slot: proxy_slot(FLAG_CROSS_CALLPATH),
                },
            ),
            data(r.dex, ICroc::readSlotCall { slot: U256::ZERO }),
        ];
        let (v, _, _, _, _, _) = tokio::try_join!(
            views(ctx, &calls, at),
            plain(ctx, r.dex, r.hashes[0], at),
            plain(ctx, r.query, r.hashes[1], at),
            plain(ctx, r.impact, r.hashes[2], at),
            plain(ctx, r.hot, r.hashes[3], at),
            plain(ctx, r.knockout, r.hashes[4], at)
        )?;
        if v.len() != 5
            || call::decode::<ICroc::dex_Call>(&v[0])? != r.dex
            || call::decode::<ICroc::dex_Call>(&v[1])? != r.dex
        {
            return Err(bad(ctx));
        }
        let word = |i: usize| call::decode::<ICroc::readSlotCall>(&v[i]);
        match stopped(word(4)?, word(2)?, word(3)?, &r) {
            Some(why) => Err(ctx.err(ErrorCode::QuoteMismatch, why)),
            None => Ok(()),
        }
    })
    .await?;
    Ok(r)
}
