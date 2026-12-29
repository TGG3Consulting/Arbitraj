//! Файл: core/cash_return_drift.rs
//! Что делает: решение 770 (критик П2.1, М5) — возврат выручки без подписи валюты и расхождение основной валюты биржи. После отката на
//! прежнюю сборку venue.quote_asset биржи могли сменить; часть возврата без подписи (UsdtReturn cur: None — старые записи и пары к
//! основной валюте) перегон прочёл бы в новой валюте: «300 USDC» ушли бы как 300 USDT. Поэтому такая часть не отправляется, пока у
//! биржи, где лежат деньги, или у биржи, куда они идут, основная валюта не вернулась (settings/venue_quotes.rs drift). Состояние — «ждёт
//! повтора» с причиной на экране сделки, счёт повторов не растёт; настройку исправили — возврат идёт сам, и после перезапуска тоже.
//! Часть с подписью валюты и биржи без расхождения — как обычно.
//! Кто вызывает: cash_return_retry.rs (settled — перед захватом повтора), cash_return_job.rs (refusal — первая попытка), manual_cash.rs
//! (refusal — «Перегнать»). От чего зависит: cash_return_parts.rs, cash_return_state.rs, settings/venue_quotes.rs, settings/store.rs
//! (подписка на изменения). Настройки: venue.quote_asset, отметка основной валюты — только чтение.

use tokio::sync::broadcast::error::RecvError;

use crate::core::types::VenueId;
use crate::settings::venue_quotes::drift;

use super::cash_return_parts as parts;
use super::cash_return_state::{self as st, UsdtReturn};
use super::engine::{Core, lk};

/// Почему часть сейчас отправлять нельзя. Принимает: ядро, id сделки, площадку части. None — можно: часть подписана валютой, расхождения
/// нет или части нет. Только память. Ошибок нет.
pub fn refusal(core: &Core, deal: &str, at: &VenueId) -> Option<String> {
    let to = {
        let deals = lk(&core.inner.deals);
        let d = deals.get(deal)?;
        match parts::get(d, Some(at))? {
            UsdtReturn::Pending { cur: None, to, .. } | UsdtReturn::Retrying { cur: None, to, .. } => to.clone(),
            UsdtReturn::NotReturned { cur: None, .. } => d.direction.buy_on.clone(),
            _ => return None,
        }
    };
    let s = &core.inner.deps.settings;
    [at, &to].into_iter().find_map(|v| drift(s, &v.0)).map(|why| format!("{why}; валюта возврата в записи не названа — деньги не отправлены"))
}

/// Ждёт, пока часть «ждёт повтора» можно отправлять: просыпается от изменения настроек. Причина — в состояние части (экран) и хронологию,
/// один раз на смену текста. Возвращает: false — настройки больше не меняются (программа закрывается), отправлять нельзя. Ошибок нет.
pub(super) async fn settled(core: &Core, deal: &str, at: &VenueId) -> bool {
    // Подписка — до чтения: изменение между чтением и ожиданием не теряется.
    let mut rx = core.inner.deps.settings.subscribe();
    let mut told: Option<String> = None;
    while let Some(why) = refusal(core, deal, at) {
        if told.as_ref() != Some(&why) {
            hold(core, deal, at, &why).await;
            told = Some(why);
        }
        if let Err(RecvError::Closed) = rx.recv().await {
            return false;
        }
    }
    true
}

/// Причина остановки — в состояние части «ждёт повтора»; сумма, площадки и счёт повторов прежние. Ошибок нет.
async fn hold(core: &Core, deal: &str, at: &VenueId, text: &str) {
    let part = lk(&core.inner.deals).get(deal).and_then(|d| parts::get(d, Some(at)).cloned());
    if let Some(mut state @ UsdtReturn::Retrying { .. }) = part {
        // Ту же причину уже записала первая попытка (cash_return_job.rs) — второй строки в хронологии нет.
        if let UsdtReturn::Retrying { why, .. } = &mut state {
            if why == text {
                return;
            }
            text.clone_into(why);
        }
        st::set(core, deal, state, &format!("Возврат USDT стоит: {text}")).await;
    }
}
