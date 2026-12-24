<!--
  Файл: ui/src/pages/Venues.svelte
  Что делает: экран «Площадки» — площадки из реестра шлюза (GET /api/venues); по каждой:
    «Проверить подключение» (POST /api/check/venue/{id}; у DEX — узел BSC и кошелёк), её секреты
    (GET /api/secrets/known, где scope = id; ключи каналов — в блоке каналов), её настройки области «площадка»
    по группам; у DEX — блоки «Справочник пулов (индексатор)», «DEX и виды пулов», «Каналы отправки» (lib/dex.svelte.js)
    и ссылка на «Маппинг кошельков» (исполнители ArbExecutor — у кошельков, решение 132).
    Секреты площадок, которых ещё нет в шлюзе (например адаптер DEX не зарегистрирован), тоже видны —
    ключ можно ввести заранее. Решение 173: итог дня площадки, её лимит дня, пауза по убытку и «Сбросить лимит дня»
    площадки (components/DayVenues.svelte). Решение 175: блок «Делистинги» биржи — пары в делистинге или «неизвестно»
    (components/Delistings.svelte, lib/delist.svelte.js). Статусы соединений, задержки и разрывы появятся, когда бэкенд начнёт их отдавать.
  Кто вызывает: App.svelte.
  От чего зависит: lib/settings.svelte.js, lib/secrets.svelte.js, lib/dex.svelte.js, components/CheckConnection.svelte,
    SecretRow.svelte, SettingEditor.svelte, PoolDirectory.svelte, DexFamilies.svelte, VenueChannels.svelte,
    ErrorText.svelte, DayVenues.svelte (lib/control.svelte.js), DayNets.svelte (решение 534: на вкладке сети — итог и лимит
    дня сети, пауза сети), Delistings.svelte (lib/delist.svelte.js),
    CexCexDeny.svelte (решение 249: у venue.cex_cex биржи — список «не взаимодействовать», окно «Настроить список»),
    DexGraph.svelte (решение 308: у DEX — блок «Граф маршрутов (фон)» и кнопка «Пересобрать граф»),
    DexUniverse.svelte (решения 563, 572: у DEX — блок «DEX ↔ DEX: вселенная пулов» и итог прохода кругов),
    NetWallets.svelte (решение 540: новая база — маппинг кошельков сети на её вкладке).
  Настройки: все с областью Venue; у DEX — с областями Dex (через DexFamilies). Решение 283: у биржи не показываются
    настройки с venue_for «Dex» в схеме (их значение читает только площадка DEX); у DEX — всё, как раньше.
-->
<script>
  import { uniq, uniqBy } from '../lib/uniq.js';
  import { store, shownAtVenue, valueKey } from '../lib/settings.svelte.js';
  import { DEXALOT_KEY, dexalotVenues } from '../lib/dexalotNetwork.js';
  import { secrets, TELEGRAM_TOKEN } from '../lib/secrets.svelte.js';
  import { dex } from '../lib/dex.svelte.js';
  import CheckConnection from '../components/CheckConnection.svelte';
  import SecretRow from '../components/SecretRow.svelte';
  import SettingEditor from '../components/SettingEditor.svelte';
  import DexFamilies from '../components/DexFamilies.svelte';
  import VenueChannels from '../components/VenueChannels.svelte';
  import PoolDirectory from '../components/PoolDirectory.svelte';
  import DexGraph from '../components/DexGraph.svelte';
  import DexUniverse from '../components/DexUniverse.svelte';
  import ErrorText from '../components/ErrorText.svelte';
  import DayVenues from '../components/DayVenues.svelte';
  import DayNets from '../components/DayNets.svelte';
  import Delistings from '../components/Delistings.svelte';
  import CexCexDeny from '../components/CexCexDeny.svelte';
  import NetWallets from '../components/NetWallets.svelte';
  import { startDelist } from '../lib/delist.svelte.js';

  startDelist();

  const groups = $derived.by(() => {
    const out = new Map();
    for (const d of store.schema?.settings ?? []) {
      // Решение 249: venue.cex_cex_deny — окном «Настроить список» у venue.cex_cex, отдельной строкой не показывается.
      // Решение 643: матрица чаевых площадки — на экране «Чаевые», тем же редактором, что у каналов.
      if (!d.scopes.includes('Venue') || d.name === 'venue.cex_cex_deny' || d.name.startsWith('send.tip_matrix')) continue;
      if (!out.has(d.group)) out.set(d.group, []);
      out.get(d.group).push(d);
    }
    return [...out];
  });

  /**
   * Решение 283: группы настроек одной площадки — без настроек, которые у неё никто не читает (venue_for «Dex» у биржи;
   * lib/settings.svelte.js shownAtVenue). Только показ: сохранённые значения не меняются. Пустая группа не показывается.
   * Принимает: id площадки. Возвращает: [[группа, [описания]]].
   */
  const groupsFor = (id) =>
    groups.map(([g, defs]) => [g, defs.filter((d) => shownAtVenue(d, id))]).filter(([, defs]) => defs.length);

  /** Имена секретов, которые показаны в блоке каналов площадки. */
  const channelSecrets = (id) => new Set((dex.byVenue[id]?.channels ?? []).map((c) => c.info.secret).filter(Boolean));
  /** Секреты площадки без секретов каналов. */
  const dexalotSources = $derived(dexalotVenues(store.venueKinds, store.values));
  const venueKeys = (id) => secrets.known.filter((k) => k.name === DEXALOT_KEY
    ? dexalotSources.includes(id) : k.scope === id && !channelSecrets(id).has(k.name));

  /** Секреты площадок, которых нет в шлюзе (без секрета Telegram — он на экране «Уведомления»). */
  const telegramScope = $derived(secrets.known.find((k) => k.name === TELEGRAM_TOKEN)?.scope);
  const pending = $derived.by(() => {
    const out = new Map();
    for (const k of secrets.known) {
      if (k.name === DEXALOT_KEY || k.scope === telegramScope || store.venues.includes(k.scope)) continue;
      if (!out.has(k.scope)) out.set(k.scope, []);
      out.get(k.scope).push(k);
    }
    return [...out];
  });
</script>

<h1>Площадки</h1>
<ErrorText text={store.error} />
<ErrorText text={secrets.error} />
{#each uniq(store.venues) as id (id)}
  {@const d = dex.byVenue[id]}
  <section class="card venue">
    <h2>{id}</h2>
    <CheckConnection url={`/api/check/venue/${encodeURIComponent(id)}`} />

    <h3>Итог дня и лимит дня</h3>
    {#if d}
      <!-- Решение 534: вкладка сети — итог и лимит дня сети, пауза сети («Старт / Стоп <сеть>»). -->
      <DayNets chain={store.values[valueKey('dex.chain', { kind: 'Venue', id })] ?? '?'} />
    {/if}
    <DayVenues only={id} />

    <h3>Делистинги (решение 175)</h3>
    <Delistings venue={id} />

    <h3>Ключи</h3>
    {#each uniqBy(venueKeys(id), (item) => item.name) as item (item.name)}
      <SecretRow {item} checkVenue={id} />
    {:else}
      <p class="muted">У площадки нет секретов в списке бэкенда.</p>
    {/each}

    {#if d?.directory}<PoolDirectory dir={d.directory} />{/if}
    <ErrorText text={d?.directoryError} />
    {#if d?.families}<DexFamilies venue={id} families={d.families} dir={d.directory} />{/if}
    <ErrorText text={d?.familiesError} />
    {#if d?.families}<DexGraph venue={id} />{/if}
    {#if d?.families}<DexUniverse venue={id} />{/if}
    {#if d?.channels}<VenueChannels venue={id} channels={d.channels} />{/if}
    <ErrorText text={d?.channelsError} />
    {#if d?.families}
      <p class="muted">Кошельки DEX, их исполнители ArbExecutor и маппинг «биржа → кошелёк» — экран <a href="#/wallets">«Маппинг кошельков»</a> (решение 132).</p>
      <!-- Решение 540: новая база — кошельки этой сети на её вкладке. -->
      <NetWallets venue={id} />
    {/if}

    <h3>Настройки площадки</h3>
    {#each groupsFor(id) as [group, defs] (group)}
      <h4>{group}</h4>
      {#each defs as def (def.name)}
        <div class="setting-line">
          <code>{def.name}</code> <span class="muted">{def.description}{def.unit ? ` (${def.unit})` : ''}</span>
          <SettingEditor {def} scope={{ kind: 'Venue', id }} />
          {#if def.name === 'venue.cex_cex' && store.venueKinds.find((x) => x.id === id)?.kind === 'Cex'}
            <CexCexDeny venue={id} />
          {/if}
        </div>
      {/each}
    {/each}
  </section>
{:else}
  <p class="muted">{store.schema ? 'В шлюзе нет зарегистрированных площадок.' : 'Загружаю…'}</p>
{/each}

{#each pending as [scope, items] (scope)}
  <section class="card venue">
    <h2>{scope} <span class="tag">нет в шлюзе</span></h2>
    <p class="muted">
      Адаптер площадки не зарегистрирован в шлюзе: проверка подключения ответит причиной, списки DEX и каналов
      и настройки площадки появятся, когда адаптер подключится. Ключи можно ввести заранее.
    </p>
    <CheckConnection url={`/api/check/venue/${encodeURIComponent(scope)}`} />
    <h3>Ключи</h3>
    {#each uniqBy(items, (item) => item.name) as item (item.name)}<SecretRow {item} />{/each}
  </section>
{/each}
