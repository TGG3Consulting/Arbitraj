<!--
  Файл: ui/src/components/WalletMap.svelte
  Что делает: вкладка «Маппинг» экрана «Маппинг кошельков» (решение 132): строка на каждую биржу реестра шлюза (список
    — от бэкенда, без перечисления здесь), строка «DEX ↔ DEX (циклы)» и «Пробы и сигналы» (симуляции налогов,
    крючков, оценки разрешений — без денег) → выпадающий список кошельков (PUT /api/wallets/map {row, wallet}).
    Биржа без кошелька — с DEX не торгует (подпись). Один кошелёк на нескольких денежных строках — явное предупреждение
    «деньги смешиваются». История «было/стало» (GET /api/wallets/history?limit=N, N задаёт зритель — PageSize).
    Решение 540 (новая база, view.per_net): строки по сети — у строки площадка DEX сети (r.venue); подпись с сетью;
    venue задан (вкладка сети, components/NetWallets.svelte) — только строки этой сети, без истории.
    Решение 573: строка «DEX ↔ DEX» — список кошельков по порядку (components/DexDexWallets.svelte).
  Кто вызывает: pages/Wallets.svelte, components/NetWallets.svelte.
  От чего зависит: lib/api.js, components/{PageSize,ErrorText,DexDexWallets}.svelte, lib/labels.js (showTime).
  Настройки: нет.
-->
<script>
  import { uniqBy } from '../lib/uniq.js';
  import { get, put, seg } from '../lib/api.js';
  import { flight } from '../lib/flight.js';
  import { showTime } from '../lib/labels.js';
  import PageSize from './PageSize.svelte';
  import ErrorText from './ErrorText.svelte';
  import DexDexWallets from './DexDexWallets.svelte';

  /** view — ответ GET /api/wallets; onchange — перечитать экран; venue — только строки этой сети (решение 540). */
  let { view, onchange, venue = null } = $props();

  let error = $state('');
  let limit = $state(null);
  let history = $state([]);

  const names = $derived(Object.fromEntries(view.wallets.map((w) => [w.id, w.name])));

  /** Строки экрана: venue задан — только этой сети (решение 540). */
  const shown = $derived(view.rows.filter((r) => !venue || r.venue === venue));

  /** Решение 667: биржи той же сети, у которых стоит кошелёк id, — для предупреждения у строки «DEX ↔ DEX». */
  const sharedWith = (r) => (id) =>
    view.rows.filter((x) => x.kind === 'cex' && x.wallet === id && x.venue === r.venue).map((x) => x.row.split('@')[0]);

  /** Подпись строки маппинга (решение 540: у строки сети — её площадка DEX, если показаны все сети). */
  function title(r) {
    const net = r.venue && !venue ? ` — сеть ${r.venue}` : '';
    if (r.kind === 'dex_dex') return `DEX ↔ DEX (циклы)${net}`;
    if (r.kind === 'probe') return `Пробы и сигналы (без денег)${net}`;
    return `${r.row.split('@')[0]} ↔ ${r.venue ?? 'DEX'}`;
  }

  /** Привязывает строку к кошельку ('' — отвязать). */
  async function bind(row, wallet) {
    error = '';
    try {
      await put('/api/wallets/map', { row, wallet: wallet || null });
      onchange?.();
    } catch (e) {
      error = e.message;
    }
  }

  /** История изменений (N — от зрителя). */
  async function read(signal) {
    if (!limit) return;
    try {
      history = await get(`/api/wallets/history?limit=${seg(String(limit))}`, signal);
    } catch (e) {
      if (!e.aborted) error = e.message;
    }
  }
  /** Один запрос в полёте (lib/flight.js); смена объёма или уход — отмена. */
  const loadHistory = flight(read);

  $effect(() => {
    void view;
    loadHistory();
    return () => loadHistory.cancel();
  });
</script>

{#each uniqBy(view.shared, (s) => s.wallet) as s (s.wallet)}
  <p class="err" role="alert">Деньги смешиваются: кошелёк «{s.name}» привязан к {s.rows.join(', ')}.</p>
{/each}

<table>
  <thead><tr><th>Строка</th><th>Кошелёк</th><th></th></tr></thead>
  <tbody>
    {#each uniqBy(shown, (r) => r.row) as r (r.row)}
      <tr>
        <td>{title(r)}</td>
        <td>
          {#if r.kind === 'dex_dex'}
            <DexDexWallets row={r.row} wallets={uniqBy(view.wallets, (w) => w.id)} sharedWith={sharedWith(r)} {onchange} />
          {:else}
          <select value={r.wallet ?? ''} onchange={(e) => bind(r.row, e.currentTarget.value)}>
            <option value="">— нет кошелька —</option>
            {#each uniqBy(view.wallets, (w) => w.id) as w (w.id)}<option value={w.id}>{w.name}</option>{/each}
          </select>
          {/if}
        </td>
        <td class="muted">
          {#if !r.wallet && r.kind === 'cex'}нет кошелька DEX — {r.row.split('@')[0]} с {r.venue ?? 'DEX'} не торгует{/if}
          {#if !r.wallet && r.kind === 'dex_dex'}циклы не исполняются{/if}
          {#if !r.wallet && r.kind === 'probe'}пробы налогов и сигналы без кошелька не считаются{/if}
        </td>
      </tr>
    {/each}
  </tbody>
</table>
<ErrorText text={error} />

{#if venue}
  <p class="muted">Кошельки и история — экран <a href="#/wallets">«Маппинг кошельков»</a>.</p>
{:else}
<h3>История изменений</h3>
<PageSize key="wallets.history" bind:value={limit} label="Записей" />
{#if !limit}
  <p class="muted">Задайте, сколько записей показать.</p>
{:else}
  <table>
    <thead><tr><th>Когда</th><th>Кто</th><th>Что</th><th>Было</th><th>Стало</th></tr></thead>
    <tbody>
      {#each history as h, i (i)}
        <tr>
          <td>{showTime(h.at)}</td>
          <td>{h.by}</td>
          <td>{h.what} {names[h.target] ?? h.target}</td>
          <td><code>{h.old === null ? '—' : JSON.stringify(h.old)}</code></td>
          <td><code>{h.new === null ? '—' : JSON.stringify(h.new)}</code></td>
        </tr>
      {/each}
    </tbody>
  </table>
{/if}
{/if}
