<!-- Настройки матричных чаевых. Каналы берутся из описаний запущенных адаптеров. -->
<script>
  import { dex, whyNoDex } from '../lib/dex.svelte.js';
  import { store, setValue, valueKey } from '../lib/settings.svelte.js';
  import Modal from '../components/Modal.svelte';

  const flag = 'channel.tip_matrix_enabled';
  const matrix = 'channel.tip_matrix';
  const scope = (id) => ({ kind: 'Channel', id });
  const current = (name, id) => store.values[valueKey(name, scope(id))];
  const channels = $derived.by(() => {
    const result = new Map();
    for (const [venue, data] of Object.entries(dex.byVenue)) {
      for (const { info } of data.channels ?? []) {
        if (!info.tips) continue;
        if (!result.has(info.id)) result.set(info.id, { info, venues: [] });
        result.get(info.id).venues.push(venue);
      }
    }
    return [...result.values()];
  });
  let editing = $state(null);
  let rows = $state([]);
  let original = $state.raw(null);
  let busy = $state(false);
  let error = $state('');
  let toggleError = $state('');

  function open(info) {
    original = $state.snapshot(current(matrix, info.id) ?? null);
    const saved = original ?? [];
    rows = saved.map((r) => ({ from: String(r.from), to: String(r.to ?? ''), pct: String(r.pct) }));
    if (original === null) rows = [{ from: '0', to: '', pct: '' }];
    editing = info;
    error = '';
  }

  function close() {
    if (!busy) editing = null;
  }

  async function toggle(info, event) {
    const input = event.currentTarget;
    const checked = input.checked;
    busy = true;
    toggleError = '';
    try {
      await setValue(flag, scope(info.id), checked);
    } catch (e) {
      input.checked = current(flag, info.id) === true;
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
      await setValue(matrix, scope(editing.id), value, original);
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
  <p>Матрица задаёт процент от ожидаемой чистой прибыли в USDT. После сохранения матрица заменяет фиксированные чаевые канала. Для выплаты нужен исполнитель V6 на кошельке BSC, свежий курс BNB и достаточная прибыль после оплаты газа и чаевых. В остальных случаях канал получает своп без матричных чаевых.</p>
  {#each channels as { info, venues } (info.id)}
    <section>
      <h2>{info.title}</h2>
      <span class="muted">{venues.join(', ')}</span>
      <label><input type="checkbox" checked={current(flag, info.id) === true} disabled={busy} onchange={(e) => toggle(info, e)} /> Чаевые</label>
      {#if current(flag, info.id) === true}
        <button onclick={() => open(info)} disabled={busy}>Настроить матрицу</button>
        {#if !current('channel.tip_address', info.id)}
          <span>Для выплаты укажите адрес получателя на экране <a href="#/channels">«Каналы отправки»</a>.</span>
        {/if}
      {/if}
    </section>
  {:else}
    <p>Адаптеры не сообщили о каналах с поддержкой чаевых. {whyNoDex()}</p>
  {/each}
  {#if toggleError}<p role="alert">{toggleError}</p>{/if}
{/if}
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
