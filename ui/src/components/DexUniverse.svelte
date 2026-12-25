<!--
  Файл: ui/src/components/DexUniverse.svelte
  Что делает: блок «DEX ↔ DEX: вселенная пулов» площадки DEX на экране «Площадки» (решения 563, 564, 572; этап 7):
    состояние службы вселенной (GET /api/venues/{id}/dex-universe — UniStatus): почему не работает (причина), импорт,
    засеяно из рынка / своих, по видам — источник, место чтения, найдено, всего; предотбор — подключено, спит, не оценено,
    не оценивается (синглтоны); пробуждения — разбужено, wake_dropped (ключей не взято сверх предела отложенных), wake_waiting
    (ждут в отложенных), перепроверка спящих (решение 669); голова и лента — общие с рынком или свои; память кругов перебора (найдено, ждут события,
    отложенные пулы, ждут глубины рынка) и изменённых пулов ждёт прохода; итог последнего прохода поиска кругов (те же
    строки, что журнал core.cycle_scan: кругов, отобрано, отрезано пределами dex_dex.enum_max_branches / enum_max_ms).
    Перечитывается при открытии, по «Обновить» и по записям журнала dex.universe / core.cycle_scan — без таймеров.
    Суд С-7-1 (Б2): «Проверить подключение» кредиторов dex_dex.lenders (POST /api/check/lenders/{id}) — по каждой строке
    код по адресу, вид отвечает своему вызову, комиссия, доступно по якорю или точная причина; только чтение.
  Кто вызывает: pages/Venues.svelte (у DEX).
  От чего зависит: lib/api.js (get, seg), lib/live.svelte.js (onLive), components/ErrorText.svelte.
  Настройки: показ имён — dex_dex.enabled, dex_dex.universe_rps, dex_dex.universe_batch, dex_dex.pairs_blocks_per_pass, dex_dex.follow_wait_max_ms, dex_dex.asleep_recheck_s, cpu.threads_max, dex.multicall3,
    dex_dex.enum_max_branches, dex_dex.enum_max_ms (задаются в «Настройках площадки»,
    раздел «DEX ↔ DEX»).
-->
<script>
  import { get, post, seg } from '../lib/api.js';
  import { onLive } from '../lib/live.svelte.js';
  import ErrorText from './ErrorText.svelte';

  /** venue — id площадки DEX. */
  let { venue } = $props();
  let st = $state(null);
  let tally = $state([]);
  let error = $state('');
  let lenders = $state([]);
  let busy = $state(false);

  /** Что делает: «Проверить подключение» кредиторов. Ошибки — в error. */
  async function checkLenders() {
    busy = true;
    error = '';
    try {
      lenders = await post(`/api/check/lenders/${seg(venue)}`);
    } catch (e) {
      error = e.message;
    } finally {
      busy = false;
    }
  }

  /** Что делает: читает GET /api/venues/{id}/dex-universe. Ошибки — в error («не применимо» — пусто). */
  async function load() {
    try {
      const r = await get(`/api/venues/${seg(venue)}/dex-universe`);
      st = r.state;
      tally = r.tally ?? [];
      error = '';
    } catch (e) {
      if (e.aborted) return;
      st = null;
      error = e.status === 400 ? '' : e.message;
    }
  }

  $effect(() => {
    load();
    return onLive((msg) => {
      const k = msg.type === 'journal' ? msg.data?.kind : '';
      if (k === 'dex.universe' || k === 'core.cycle_scan') load();
    });
  });

  const s = $derived(st?.status);
</script>

<h3>DEX ↔ DEX: вселенная пулов — решения 563, 572</h3>
<button onclick={load}>Обновить</button>
{#if st && !st.started && !s}
  <p class="muted">{st.reason}</p>
{:else if st}
  {#if s?.reason}<p class="err">Служба не работает: {s.reason}</p>{/if}
  {#if s?.import}<p class="muted">{s.import}</p>{/if}
  <table>
    <tbody>
      <tr><td>Пулов: засеяно из рынка / своих</td><td>{s.seeded} / {s.own}</td></tr>
      <tr><td>Предотбор: подключено / спит / не оценено / не оценивается / островов сейчас (нет пути к ликвидной монете, спят)</td><td>{s.attached} / {s.asleep} / {s.unpriced} / {s.singletons} / {s.islands ?? 0}</td></tr>
      {#each s.pairs ?? [] as x}<tr><td>Все пары ({x[0]}): монет компоненты / место / всего блоков круга (dex_dex.pairs_blocks_per_pass)</td><td>{x[1]} / {x[2]} / {x[3]}</td></tr>{/each}
      <tr><td>Пробуждено событием ликвидности</td><td>{s.woken}</td></tr>
      <tr><td>Пробуждения: не взято сверх предела (wake_dropped) / ждут в отложенных (wake_waiting)</td><td class:err={s.wake_dropped > 0}>{s.wake_dropped} / {s.wake_waiting}</td></tr>
      {#if s.recheck?.lap_s != null || s.recheck?.read > 0}
        <tr><td>Перепроверка спящих (dex_dex.asleep_recheck_s): спит — не подключено / подключено; перечитано в круге / за минуту</td><td>{s.recheck.asleep} / {s.recheck.thin}; {s.recheck.read} / {s.recheck.minute}</td></tr>
        <tr><td>Перепроверка: прошло порог / подключённых разбужено; последний круг: перечитано / секунд</td><td>{s.recheck.woken} / {s.recheck.woken_thin}; {s.recheck.lap_read} / {s.recheck.lap_s ?? '—'}</td></tr>
      {/if}
      <tr><td>Голова и лента</td><td>{s.shared_head ? 'общие с рынком' : 'свои'}{st.own_head ? ' (свой сеанс — экземпляр без бирж)' : ''}</td></tr>
      <tr><td>Изменённых пулов ждёт прохода</td><td>{st.changed}</td></tr>
      {#if st.memory}
        <tr><td>Память кругов: найдено / ждут события / отложено пулов / ждут глубины рынка</td><td>{st.memory.kept} / {st.memory.waiting} / {st.memory.pending} / {st.memory.no_depth}</td></tr>
      {:else}
        <tr><td>Память кругов</td><td class="muted">занята проходом — «Обновить» позже</td></tr>
      {/if}
    </tbody>
  </table>
  {#if s.found?.length}
    <table>
      <thead><tr><th>Вид</th><th>Источник</th><th>Найдено</th><th>Место чтения</th><th>Всего</th></tr></thead>
      <tbody>
        {#each s.found as f, i (i)}
          <tr><td>{f[0]}</td><td>{f[1]}</td><td>{f[2]}</td><td>{f[3]}</td><td>{f[4] ?? '—'}</td></tr>
        {/each}
      </tbody>
    </table>
  {/if}
{/if}
<h4>Кредиторы флеш-займа (dex_dex.lenders)</h4>
<button disabled={busy} onclick={checkLenders}>{busy ? 'Проверяю…' : 'Проверить подключение'}</button>
{#each lenders as l, i (i)}
  <p class={l.ok ? 'ok' : 'err'}>{l.ok ? 'Подключено' : 'Сбой'}: {l.details}</p>
{/each}
<h4>Итог последнего прохода поиска кругов (журнал core.cycle_scan)</h4>
{#each tally as t, i (i)}
  <p class="muted">{t[0]}</p>
{:else}
  <p class="muted">Проходов ещё не было (или направление выключено — dex_dex.enabled).</p>
{/each}
<ErrorText text={error} />
