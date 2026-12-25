<!-- Настройки матричных чаевых: каналы BSC (из описаний запущенных адаптеров) и площадки Ethereum, Base, Arbitrum (решение 643). -->
<script>
  import { dex, whyNoDex } from '../lib/dex.svelte.js';
  import { store, setValue, valueKey } from '../lib/settings.svelte.js';
  import Modal from '../components/Modal.svelte';

  /** Значение настройки у цели: канала или площадки. */
  const current = (name, scope) => store.values[valueKey(name, scope)];
  /** Каналы с чаевыми: у каждого своя матрица. */
  const channels = $derived.by(() => {
    const result = new Map();
    for (const [venue, data] of Object.entries(dex.byVenue)) {
      for (const { info } of data.channels ?? []) {
        if (!info.tips) continue;
        if (!result.has(info.id)) result.set(info.id, { ...target('Channel', info.id, info.title, 'channel'), venues: [] });
        result.get(info.id).venues.push(venue);
      }
    }
    return [...result.values()];
  });
  /** Площадки сетей, где чаевые платятся ценой за газ: одна матрица на площадку. */
  const venues = $derived(
    (store.schema?.dex_profiles ?? [])
      .filter((p) => store.venues.includes(p.venue))
      .map((p) => target('Venue', p.venue, p.venue, 'send')),
  );
  /** Решение 667: своя матрица кругов DEX ↔ DEX — одна на все площадки; не задана — матрица площадки. */
  const circle = target('VenueDir', 'dex_dex', 'DEX ↔ DEX (все круги)', 'send');
  const circleOwn = $derived(current(circle.flag, circle.scope) !== undefined || current(circle.matrix, circle.scope) !== undefined);
  function target(kind, id, title, prefix) {
    return { scope: { kind, id }, title, flag: `${prefix}.tip_matrix_enabled`, matrix: `${prefix}.tip_matrix` };
  }
  let editing = $state(null);
  let rows = $state([]);
  let original = $state.raw(null);
  let busy = $state(false);
  let error = $state('');
  let toggleError = $state('');

  function open(t) {
    original = $state.snapshot(current(t.matrix, t.scope) ?? null);
    const saved = original ?? [];
    rows = saved.map((r) => ({ from: String(r.from), to: String(r.to ?? ''), pct: String(r.pct) }));
    if (original === null) rows = [{ from: '0', to: '', pct: '' }];
    editing = t;
    error = '';
  }

  function close() {
    if (!busy) editing = null;
  }

  async function toggle(t, event) {
    const input = event.currentTarget;
    const checked = input.checked;
    busy = true;
    toggleError = '';
    try {
      await setValue(t.flag, t.scope, checked);
    } catch (e) {
      input.checked = current(t.flag, t.scope) === true;
      toggleError = e.message;
    } finally {
      busy = false;
    }
  }

  /** Круги снова по матрице площадки: оба значения пары очищены. */
  async function inherit() {
    busy = true;
    toggleError = '';
    try {
      await setValue(circle.flag, circle.scope, null);
      await setValue(circle.matrix, circle.scope, null);
    } catch (e) {
      toggleError = e.message;
    } finally {
      busy = false;
    }
  }

  async function save() {
    error = '';
    busy = true;
    try {
      const value = rows.map((r) => ({
        from: r.from.trim(), to: r.to.trim() || null, pct: r.pct.trim(),
      }));
      await setValue(editing.matrix, editing.scope, value, original);
      editing = null;
    } catch (e) {
      error = e.message;
    } finally {
      busy = false;
    }
  }
</script>

<h1>Чаевые</h1>
{#if !dex.loaded || !store.schema}
  <p>Загружаю настройки…</p>
{:else}
  {#if channels.length || !venues.length}
  <p>Матрица задаёт процент от ожидаемой чистой прибыли в USDT. После сохранения матрица заменяет фиксированные чаевые канала. Для выплаты нужен исполнитель V6 на кошельке BSC, свежий курс BNB и достаточная прибыль после оплаты газа и чаевых. В остальных случаях канал получает своп без матричных чаевых.</p>
  {#each channels as t (t.scope.id)}
    <section>
      <h2>{t.title}</h2>
      <span class="muted">{t.venues.join(', ')}</span>
      {@render controls(t)}
      {#if current(t.flag, t.scope) === true && !current('channel.tip_address', t.scope)}
        <span>Для выплаты укажите адрес получателя на экране <a href="#/channels">«Каналы отправки»</a>.</span>
      {/if}
    </section>
  {:else}
    <p>Адаптеры не сообщили о каналах с поддержкой чаевых. {whyNoDex()}</p>
  {/each}
  {/if}
  {#if venues.length}
    <h2>Ethereum, Base, Arbitrum</h2>
    <p>Одна матрица на площадку, ступени те же. Чаевые платятся ценой за газ, адрес получателя и исполнитель V6 не нужны. В Ethereum — только закрытым строителям, в открытом канале чаевые не поднимаются. После чаевых остаётся не меньше порога сделки; у покупки без границы по порогу прибыли процент берётся от плановой прибыли, и при исполнении по самому минимуму прибыль после чаевых может быть ниже порога.</p>
    <p>Пока матрица включена, доля send.buy_tip_share_pct не платится, а у кругов DEX ↔ DEX самоподстройка доли стоит. Выключите матрицу — доля продолжит с прежнего значения.</p>
    {#each venues as t (t.scope.id)}
      <section>
        <h2>{t.title}</h2>
        {@render controls(t)}
        {#if current(t.flag, t.scope) === true && current('send.tip_cap_gwei', t.scope) === undefined}
          <span>Задайте send.tip_cap_gwei в настройках площадки: без предела за газ чаевые не поднимаются.</span>
        {/if}
      </section>
    {/each}
    <h2>Круги отдельно от сделок с биржами</h2>
    <p>Своё значение кругов сильнее матрицы площадки и покупок с биржами не меняет. Сейчас: {circleOwn ? 'своё' : 'как у площадки'}. Снятая галочка — круги матрицу не платят.</p>
    <section>
      <h2>{circle.title}</h2>
      {@render controls(circle)}
      {#if circleOwn}<button onclick={inherit} disabled={busy}>Как у площадки</button>{/if}
    </section>
  {/if}
  {#if toggleError}<p role="alert">{toggleError}</p>{/if}
{/if}
{#snippet controls(t)}
  <label><input type="checkbox" checked={current(t.flag, t.scope) === true} disabled={busy} onchange={(e) => toggle(t, e)} /> Чаевые</label>
  {#if current(t.flag, t.scope) === true}
    <button onclick={() => open(t)} disabled={busy}>Настроить матрицу</button>
  {/if}
{/snippet}
{#if editing}
  <Modal title={`Матрица чаевых · ${editing.title}`} onclose={close}>
    <p>«От» включается, «До» исключается. Пустое «До» в последней строке снимает верхнюю границу. Между диапазонами чаевые равны нулю.</p>
    <table>
      <thead><tr><th>ОТ, USDT</th><th>ДО, USDT</th><th>Процент от прибыли</th><th></th></tr></thead>
      <tbody>
        {#each rows as row, i}
          <tr>
            <td><input aria-label={`От, строка ${i + 1}`} inputmode="decimal" bind:value={row.from} disabled={busy} /></td>
            <td><input aria-label={`До, строка ${i + 1}`} inputmode="decimal" bind:value={row.to} disabled={busy} /></td>
            <td><input aria-label={`Процент, строка ${i + 1}`} inputmode="decimal" bind:value={row.pct} disabled={busy} /></td>
            <td><button disabled={busy} onclick={() => rows.splice(i, 1)}>Удалить</button></td>
          </tr>
        {/each}
      </tbody>
    </table>
    <button aria-label="Добавить строку" disabled={busy} onclick={() => rows.push({ from: rows.at(-1)?.to ?? '', to: '', pct: '' })}>+</button>
    {#if error}<p role="alert">{error}</p>{/if}
    <footer><button disabled={busy} onclick={save}>Сохранить</button><button disabled={busy} onclick={close}>Отмена</button></footer>
  </Modal>
{/if}
<style>
  section, footer { display:flex; flex-wrap:wrap; align-items:center; gap: 0.8rem; padding: .6rem 0; }
  section { border-bottom: 1px solid var(--line); }
  h2 { font-size: 1rem; margin: 0; }
  input[inputmode] { width: 100%; min-width: 3rem; max-width: 12rem; }
  [role="alert"] { color: var(--err); }
</style>
