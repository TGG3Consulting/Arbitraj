<!--
  Файл: ui/src/components/RuleHistory.svelte
  Что делает: история изменений правил шлюза (GET /api/rules/history?limit=N) — этап 4 полного цикла, решение
    владельца 03.12.2026: когда, правило №, было → стало (JSON правила; «создано» — старого нет), кто. Сколько
    записей — поле PageSize (без значения по умолчанию). Перечитывается по записям журнала «rules.*».
  Кто вызывает: pages/Rules.svelte.
  От чего зависит: lib/api.js, lib/live.svelte.js, lib/flight.js, lib/labels.js, components/PageSize.svelte,
    ErrorText.svelte.
  Настройки: нет.
-->
<script>
  import { get } from '../lib/api.js';
  import { onLive, lagFor } from '../lib/live.svelte.js';
  import { flight } from '../lib/flight.js';
  import { showTime } from '../lib/labels.js';
  import PageSize from './PageSize.svelte';
  import ErrorText from './ErrorText.svelte';

  let limit = $state(null);
  let rows = $state([]);
  let error = $state('');

  /** Читает историю; без размера страницы не читает (signal — отмена). Ошибка — в error; отмена — ничего. */
  async function read(signal) {
    if (limit === null) return;
    try {
      rows = await get(`/api/rules/history?limit=${limit}`, signal);
      error = '';
    } catch (e) {
      if (!e.aborted) error = e.message;
    }
  }
  /** Один запрос в полёте (lib/flight.js); смена объёма или уход — отмена. */
  const load = flight(read);

  $effect(() => {
    load();
    const off = onLive((m) => {
      if (lagFor(m, 'journal') || (m.type === 'journal' && m.data.kind.startsWith('rules.'))) load();
    });
    return () => {
      off();
      load.cancel();
    };
  });
</script>

<div class="history">
  <h2>История изменений</h2>
  <PageSize key="rules.history.limit" bind:value={limit} label="Записей истории:" />
  {#if limit === null}
    <p class="muted">Укажите, сколько записей истории показывать.</p>
  {:else if rows.length === 0}
    <p class="muted">Изменений не было.</p>
  {:else}
    <table>
      <thead><tr><th>Когда</th><th>Правило</th><th>Было</th><th>Стало</th><th>Кто</th></tr></thead>
      <tbody>
        {#each rows as r, i (i)}
          <tr>
            <td>{showTime(r.at)}</td><td>№{r.rule_id}</td>
            <td>{#if r.old}<code>{JSON.stringify(r.old)}</code>{:else}<span class="muted">создано</span>{/if}</td>
            <td><code>{JSON.stringify(r.new)}</code></td><td>{r.by}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
  <ErrorText text={error} />
</div>
