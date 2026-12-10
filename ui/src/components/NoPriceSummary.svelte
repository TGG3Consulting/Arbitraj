<!--
  Файл: components/NoPriceSummary.svelte
  Что делает: решение 510 — сводка «нет цены» по видам причины (код шлюза или свой вид ядра), сторонам и площадкам;
    выбор вида фильтрует строки «Живого экрана». Считается на сервере при запросе (кнопка «Обновить»), без живых пересчётов.
  Кто вызывает: pages/Live.svelte.
  От чего зависит: lib/api.js (GET /api/spreads/no_price), components/ErrorText.svelte.
-->
<script>
  import { get } from '../lib/api.js';
  import ErrorText from './ErrorText.svelte';

  /** kind — выбранный вид ('' — все строки); связывается со страницей. */
  let { kind = $bindable('') } = $props();
  let data = $state(null);
  let error = $state('');
  const SIDE = { Buy: 'покупка', Sell: 'продажа' };

  /** Запрашивает сводку. Ошибка — в error. */
  async function load() {
    try {
      data = await get('/api/spreads/no_price');
      error = '';
    } catch (e) {
      error = e.message;
    }
  }
</script>

<details>
  <summary>Нет цены — по видам причины</summary>
  <ErrorText text={error} />
  <div class="row">
    <button onclick={load}>Обновить</button>
    <label class="inline">
      фильтр по виду
      <select bind:value={kind}>
        <option value="">все строки</option>
        {#each Object.keys(data?.by_kind ?? {}) as k}<option value={k}>{k}</option>{/each}
      </select>
    </label>
    {#if data}<span>всего: {data.total}</span>{/if}
  </div>
  {#if data}
    <table>
      <thead><tr><th>Вид</th><th>Сторона</th><th>Площадка</th><th>Направлений</th></tr></thead>
      <tbody>
        {#each data.rows as r}
          <tr><td>{r.kind}</td><td>{SIDE[r.side] ?? '—'}</td><td>{r.venue ?? '—'}</td><td>{r.count}</td></tr>
        {/each}
      </tbody>
    </table>
  {/if}
</details>
