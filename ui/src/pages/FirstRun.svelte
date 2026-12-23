<!--
  Файл: ui/src/pages/FirstRun.svelte
  Что делает: экран «Первый запуск» — СОВЕТУЕМЫЕ стартовые значения настроек по разделам (GET /api/first-run).
    У каждой строки: имя настройки, область, готовое значение ИЛИ метод (для капитал-зависимых money.*/risk.*),
    обоснование и источник. Решение 604: у строк с областью — «Сейчас: …» (задано именно в этой области), отличие от
    совета по смыслу (settings/advice.rs), фильтр «только отличия» и число отличий на разделе; деньги и риск не
    показываются. Кнопка «Заполнить форму настроек» ПРЕДзаполняет поля на экране «Настройки» только у НЕ заданных;
    отличающиеся — отдельной кнопкой. Тигран смотрит и сохраняет сам, обычным путём, с журналом.
    НИКОГДА не сохраняет настройки автоматически. Значения — советы, не значения по умолчанию движка.
  Кто вызывает: App.svelte.
  От чего зависит: lib/remote.svelte.js, lib/firstRun.svelte.js, lib/router.svelte.js, lib/settings.svelte.js (href для ссылок на настройки),
    components/NoData.svelte, ErrorText.svelte.
  Настройки: нет своих (строки ссылаются на существующие настройки docs/SETTINGS.md).
-->
<script>
  import { remote } from '../lib/remote.svelte.js';
  import { setPrefill } from '../lib/firstRun.svelte.js';
  import { href } from '../lib/router.svelte.js';
  import { store, valueKey } from '../lib/settings.svelte.js';
  import NoData from '../components/NoData.svelte';
  import ErrorText from '../components/ErrorText.svelte';

  const fr = remote('/api/first-run', ['settings']);
  let onlyDiff = $state(false);

  const rows = $derived(fr.data ? fr.data.section.flatMap((x) => x.rec) : []);
  /** Строка с готовым значением и областью — её можно предзаполнить в форме настроек. */
  const fillable = (r) => r.value != null && !!r.prefill;
  /** Не заданные. У денег и риска бэкенд текущего не отдаёт (hidden) — задано ли, видно по самим настройкам. */
  const isSet = (r) => r.current != null || (r.hidden && store.values[valueKey(r.name, r.prefill)] !== undefined);
  const empty = $derived(rows.filter((r) => fillable(r) && !isSet(r)));
  const differ = $derived(rows.filter((r) => r.diff === 'value'));
  const count = (list, kind) => list.filter((r) => r.diff === kind).length;

  /** Кладёт советы в хранилище предзаполнения и открывает «Настройки». Сохраняет Тигран сам. */
  function fill(list, over) {
    setPrefill(list.map((r) => ({ name: r.name, scope: { kind: r.prefill.kind, id: r.prefill.id }, value: r.value, over })));
    location.hash = href('settings');
  }

  const shown = $derived(
    (fr.data?.section ?? []).map((x) => ({ ...x, list: onlyDiff ? x.rec.filter((r) => r.diff) : x.rec })).filter((x) => x.list.length),
  );
  const text = (v) => ({ true: 'да', false: 'нет' }[v] ?? v);
</script>

<h1>Первый запуск</h1>
<NoData text={fr.noData} />
<ErrorText text={fr.error} />
{#if fr.loading}
  <p class="muted">Загружаю…</p>
{:else if fr.data}
  <div class="advisory">
    <strong>Это советы, а не готовые настройки.</strong>
    <p>{fr.data.note}</p>
    <p class="muted">{fr.data.source_note}</p>
    <button onclick={() => fill(empty, false)} disabled={!empty.length}>
      Заполнить форму настроек: не заданные{empty.length ? ` (${empty.length})` : ''}
    </button>
    <button onclick={() => fill(differ, true)} disabled={!differ.length}>
      Заполнить отличающиеся{differ.length ? ` (${differ.length})` : ''}
    </button>
    <span class="muted small">
      Предзаполнит поля на экране «Настройки» советуемыми значениями — вы смотрите и сохраняете сами. Первая кнопка не
      трогает то, что вы уже задали; вторая предложит совет поверх вашего значения.
      Лимиты денег и риска не предзаполняются, даже если есть совет с числом, — их вводите вы.
    </span>
    <p><label class="inline"><input type="checkbox" bind:checked={onlyDiff} /> только отличия</label></p>
  </div>
  {#if onlyDiff && !shown.length}<p>Отличий от советуемого нет.</p>{/if}

  {#each shown as s, si (`${s.title}|${si}`)}
    <section class="block">
      <h2>{s.title}</h2>
      {#if count(s.rec, 'value') || count(s.rec, 'order')}
        <p class="diff">Отличий: {count(s.rec, 'value')}{count(s.rec, 'order') ? `, другой порядок списка: ${count(s.rec, 'order')}` : ''}</p>
      {/if}
      <p class="muted">{s.intro}</p>
      {#each s.list as r, ri (`${r.name}|${ri}`)}
        <article class="card">
          <header>
            <a href={href('settings')}><code>{r.name}</code></a>
            <span class="muted small">{r.area}{r.unit ? `, ${r.unit}` : ''}</span>
          </header>
          {#if r.value != null}
            <p class="val">Советуем: <strong>{text(r.value)}</strong></p>
            {#if r.hidden}
              <p class="muted small">Деньги и риск — текущее значение смотрите в «Настройках».</p>
            {:else if r.prefill}
              <p class={r.diff ? 'val diff' : 'val'}>
                Сейчас: {#if r.current == null}<span class="muted">не задано</span>{:else}<strong>{r.current}</strong>{/if}
                {#if r.diff === 'value'} — отличается от советуемого{/if}
                {#if r.diff === 'order'} — те же элементы, другой порядок: важно, если в списке значима позиция{/if}
              </p>
            {/if}
          {:else}
            <p class="method"><span class="tag">метод</span> {r.method}</p>
          {/if}
          <p class="muted">{r.rationale}</p>
          {#if r.source}<p class="muted small">Источник: {r.source}</p>{/if}
        </article>
      {/each}
    </section>
  {/each}
{/if}

<style>
  .advisory { border: 1px solid var(--line, #c9b458); background: color-mix(in srgb, #c9b458 12%, transparent); border-radius: 8px; padding: 12px 16px; margin-bottom: 20px; }
  .advisory p { margin: 6px 0; }
  .advisory button { margin: 8px 12px 6px 0; }
  .block { margin-bottom: 20px; }
  .block > .muted { margin-top: 0; }
  .card { margin: 8px 0; }
  .card header { display: flex; gap: 10px; align-items: baseline; flex-wrap: wrap; }
  .val { margin: 6px 0 4px; }
  .method { margin: 6px 0 4px; }
  .small { font-size: 14px; }
  .diff { color: var(--unset); }
</style>
