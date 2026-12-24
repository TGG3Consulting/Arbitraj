//! Файл: core/place_attach_tests.rs
//! Что делает: решение 616 (Ф5 решения 579) — строка маппинга биржи снята или добавлена: ядро отдаёт адаптеру DEX новое
//! «у сети есть биржи» сразу, без пересборки справочника. Настоящие ядро (test_core.rs), настройки, маппинг и адаптер
//! bsc_dex (узел не задан — его задачи ждут настройку); виды площадок — bsc_dex и bingx.
//! Кто вызывает: cargo test (модуль подключён в core/place_attach.rs).
//! От чего зависит: core/{test_core, place_attach}.rs, venues/bsc_dex (BscDex, settings_epoch::tests::ctx).

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::core::engine::wr;
use crate::settings::scope::Scope;
use crate::venues::bsc_dex::{BscDex, ctx::Ctx, settings_epoch};

/// Что отдано адаптеру bsc_dex. Ошибок нет.
fn sent(core: &Core) -> Option<Want> {
    lk(&core.inner.place579.slots).get(&VenueId("bsc_dex".into())).and_then(|s| s.sent)
}

/// Ждёт, пока адаптеру не отдано `want` (до 10 с). Ошибок нет (паника теста).
async fn wait(core: &Core, want: Want) {
    for _ in 0..500 {
        if sent(core) == Some(want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("адаптеру отдано {:?}, ждали {want:?}", sent(core));
}

#[tokio::test]
async fn mapping_change_reaches_the_place_without_rebuild() {
    let path = std::env::temp_dir().join(format!("arb-place-616-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let s = core.inner.deps.settings.clone();
    let c = Ctx { settings: s.clone(), ..settings_epoch::tests::ctx("place-616").await };
    core.inner.deps.gw.register(Arc::new(BscDex::new(c))).await;
    let kind = |v: &str, k| (VenueId(v.into()), k);
    *wr(&core.inner.kinds) = vec![kind("bsc_dex", VenueKind::Dex), kind("bingx", VenueKind::Cex)];
    let a = s.accounts();
    a.add("w1", "w1", "dex_key_w1", "bsc_dex:w1", "тест").await.unwrap();
    let row = a.row_key("bingx", "bsc_dex").into_owned();
    a.map_set(&row, Some("w1"), "тест").await.unwrap();
    assert!(sent(&core).is_none(), "до первой пересборки маппинг Площадку не трогает");
    for v in ["bingx", "bsc_dex"] {
        s.set("venue.enabled", Scope::Venue(v.into()), Some(json!(true)), "тест").await.unwrap();
    }
    wait(&core, Want::Attach { cexless: false }).await;
    a.map_set(&row, None, "тест").await.unwrap();
    wait(&core, Want::Attach { cexless: true }).await;
    a.map_set(&row, Some("w1"), "тест").await.unwrap();
    wait(&core, Want::Attach { cexless: false }).await;
}
