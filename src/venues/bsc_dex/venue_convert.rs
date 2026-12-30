//! Файл: venues/bsc_dex/venue_convert.rs
//! Что делает: решение 571 (проект 4.9а) — обмен выручки цикла DEX ↔ DEX в валюту dex_dex.proceeds_token: реализация
//! объявлений шлюза dex_convert_quote / dex_convert_trade / dex_convert_resolve (venue.rs — вызовы).
//! Окружение convert_quoting: котировка рынка площадки (реестр, рыночная очередь — классы Quote / Trade, В3) с
//! Ctx.convert = true (exec_info отдаёт исполнитель КОШЕЛЬКА, не заёмщика — обмен идёт формами кошелька, допуск пулов по
//! тому, кто исполнит) и токенами с якорем — usdt() = валюта обмена (tokens_convert.rs). Котировка — Quoting::quote
//! «база → валюта» (продажа базы); затраты вне цены (газ в нативной монете) пересчитываются в валюту обмена по лучшему
//! пулу «обёртка натива → валюта» реестра (quote/rate.rs) — ядро (core/proceeds_quote.rs) сравнивает газ с выходом в
//! валюте. Пул, записанный валютой обмена, продаёт всё равно базу (any_side; exec/live.rs, критик П4.3, К1). Сделка — существующее exec::trade::trade (верификация, формы прямая / умная / исполнитель кошелька / бандл,
//! проба, разрешения, один раз без повторов) → решение 222 (balance_fact, по валюте якоря) → «чем найти»
//! (resolve::attach). KyberSwap, «лучший из двух», RFQ и внешние источники не используются. Выяснение — resolve::trade
//! (тот же механизм, что у свопа; контекст разбора несёт адреса токенов).
//! Граф — вселенная площадки (этап 5: universe_link.rs cycle_quoting — в экземпляре с биржами засеяна рыночным
//! реестром; вселенной нет — рыночный реестр, как раньше); курс газа — пары реестра вселенной, при промахе — рынка.
//! Решение 579 (этап 2): котировка и сделка — cycle_parts.rs cycle_q (в П без вселенной — причина); сверка исхода — в П по
//! голове окружения цикла (resolve_parts), без требования готовой вселенной.
//! Кто вызывает: venue.rs (Venue::dex_convert_*).
//! От чего зависит: parts.rs (quoting, env), tokens_convert.rs, quote/{mod, rate}.rs, exec/{trade, balance_fact}.rs,
//! resolve.rs, gas_ticker.rs, num.rs.
//! Настройки: dex.native_wrapped (курс газа); через вызываемые — как у trade.

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cost, Quote, Side, TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::pending::PendingRef;
use crate::gateway::urgency::{self, Urgency as Class, scope};

use super::BscDex;
use super::exec::txs::Env;
use super::pools::registry::Registry;
use super::quote::{Quoting, rate};
use super::{exec, num, resolve};

impl Quoting {
    /// Решение 770: пул валюты сделки бывает записан и её стороной (coin) — у продажи за другую валюту и у обмена выручки кругов. У прочих сделок
    /// расчётная монета — всегда встречная. Ошибок нет.
    pub fn any_side(&self) -> bool {
        self.tokens.other_cash() || self.ctx.convert
    }
}

impl BscDex {
    /// Что делает: окружение обмена выручки (см. шапку). Принимает: валюту. Ошибки: NotConfigured — у валюты нет адреса.
    /// Решение 579: `strict` — котировка и сделка (в П без вселенной — причина, Р3); сверка исхода (`strict` = нет) — при
    /// такой причине прежний cycle_quoting: исход выясняется и без готовой вселенной (очередь кошелька не висит).
    fn convert_quoting(&self, cur: &Asset, strict: bool) -> GatewayResult<(Quoting, Env)> {
        let ctx = &self.p.ctx;
        let addr = cur.contract.ok_or_else(|| {
            ctx.err(ErrorCode::NotConfigured, format!("валюта обмена {} без адреса (dex_dex.proceeds_token)", cur.ticker))
        })?;
        // Этап 5 (решение 571): граф вселенной (cycle_quoting — с биржами засеян рынком), окружение отправки цикла;
        // решение 579 (Р3): в П без вселенной — причина (cycle_parts.rs cycle_q).
        let q = match self.p.cycle_q() {
            Err(e) if strict => return Err(e),
            r => r.unwrap_or_else(|_| self.p.cycle_quoting()),
        };
        let (mut q, mut env) = (q, self.p.cycle_env());
        q.ctx.convert = true;
        q.tokens = q.tokens.anchored(addr);
        env.ctx.convert = true;
        Ok((q, env))
    }

    /// Что делает: котировка обмена qty базы в валюту (см. шапку). Ошибки: NotConfigured, NoRoute, StaleData, узел;
    /// NoRoute — затрата вне цены не в нативной монете и не в валюте.
    pub(super) async fn convert_quote(&self, cur: &Asset, base: &Asset, qty: Decimal) -> GatewayResult<Quote> {
        let (q, _) = self.convert_quoting(cur, true)?;
        let class = urgency::is_set().unwrap_or(Class::Quote);
        let mut quote = scope(class, q.quote(base, Side::Sell, qty)).await?;
        quote.costs = in_currency(&q, cur, quote.costs).await?;
        Ok(quote)
    }

    /// Что делает: сделка обмена (см. шапку). Ошибки: как exec::trade::trade (с фактом транзакции и «чем найти»).
    pub(super) async fn convert_trade(&self, cur: &Asset, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.p.ctx.bound()?;
        let (q, env) = self.convert_quoting(cur, true)?;
        let r = scope(Class::Trade, exec::trade::trade(&q, &env, &self.p.nonces, req)).await;
        exec::balance_fact::apply(&q.ctx, &q.tokens, r).await.map_err(resolve::attach)
    }

    /// Что делает: исход обмена с неизвестным исходом по «чем найти» (resolve::trade, как resolve_trade). Возвращает:
    /// Some(итог) / None — пока нет. Ошибки: как resolve_trade.
    pub(super) async fn convert_resolve(&self, cur: &Asset, req: TradeRequest, p: &PendingRef) -> GatewayResult<Option<TradeResult>> {
        self.p.ctx.bound()?;
        let (q, _) = self.convert_quoting(cur, false)?;
        // Решение 579 (cc 3): в П — Parts с головой окружения цикла (cycle_parts.rs resolve_parts), иначе как было.
        let parts = self.p.resolve_parts();
        let work = async {
            match resolve::trade(&parts, req, p).await? {
                Some(t) => exec::balance_fact::apply(&q.ctx, &q.tokens, Ok(t)).await.map(Some),
                None => Ok(None),
            }
        };
        scope(Class::Trade, work).await
    }
}

/// Что делает: затраты вне цены — в валюту обмена: газ (нативная монета) × курс «обёртка → валюта» лучшего пула реестра;
/// затраты в валюте — как есть; в цене — как есть. Ошибки: NoRoute (иная монета, пула нет), NotConfigured, узел.
async fn in_currency(q: &Quoting, cur: &Asset, costs: Vec<Cost>) -> GatewayResult<Vec<Cost>> {
    let ctx = &q.ctx;
    let gas_t = super::gas_ticker::label(ctx);
    let mut out = Vec::with_capacity(costs.len());
    for mut c in costs {
        if !c.in_price && c.asset != cur.ticker {
            if c.asset != gas_t {
                let why = format!("затрата обмена в {} — не газ и не валюта обмена {}", c.asset, cur.ticker);
                return Err(ctx.err(ErrorCode::NoRoute, why));
            }
            let cash = q.tokens.usdt(ctx)?;
            let wei = num::to_units(c.amount, num::NATIVE_DECIMALS)
                .ok_or_else(|| ctx.err(ErrorCode::BadResponse, "газ обмена не в единицах"))?;
            let wn = ctx.addr("dex.native_wrapped")?;
            // Пары реестра вселенной — свои; пул рынка (peer, засев) — при промахе своих.
            // Пул «обёртка — валюта» бывает записан и валютой обмена — такой берётся, когда прямого нет.
            let turned = |reg: &Registry| rate::best_in(ctx, &reg.pair_arcs(cash, wn), wn, wn, wei);
            let units = rate::to_usdt(ctx, &q.reg, cash, wn, wei)
                .or_else(|e| match q.reg.peer() {
                    Some(p) => rate::to_usdt(ctx, p, cash, wn, wei),
                    None => Err(e),
                })
                .or_else(|e| turned(&q.reg).or_else(|_| q.reg.peer().map_or(Err(e), |p| turned(p))))?;
            let dec = q.tokens.decimals(ctx, cash).await?;
            c.amount = num::to_decimal(units, dec).ok_or_else(|| ctx.err(ErrorCode::BadResponse, "газ обмена не в числах"))?;
            c.asset = cur.ticker.clone();
        }
        out.push(c);
    }
    Ok(out)
}
