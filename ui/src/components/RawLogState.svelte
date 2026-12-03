<!--
  Файл: ui/src/components/RawLogState.svelte
  Что делает: строка состояния сырого журнала (GET /api/raw-log; этап 2 полного цикла, 03.12.2026): сколько записей
    ждёт диска, потери по площадке и виду (msg — сообщения площадок, node_rpc — ответы узла), время постановки ответа
    узла в очередь (число, среднее, максимум, мкс). Перечитывается кнопкой «Обновить» и по записи журнала «raw.lost».
    Запись ответов узла включает настройка raw.node_rpc (по площадке, экран «Настройки», группа «Система»).
  Кто вызывает: pages/Journal.svelte.
  От чего зависит: lib/api.js, lib/live.svelte.js, lib/flight.js, components/ErrorText.svelte.
  Настройки: нет (показ).
-->
<script>
  import { get } from '../lib/api.js';
  import { onLive } from '../lib/live.svelte.js';
  import { flight } from '../lib/flight.js';
  import ErrorText from './ErrorText.svelte';

  let st = $state(null);
  let error = $state('');

  /** Читает состояние (signal — отмена). Ошибка — в error; отмена — ничего. */
  async function read(signal) {
    try {
      st = await get('/api/raw-log', signal);
      error = '';
    } catch (e) {
      if (!e.aborted) error = e.message;
    }
  }
  const load = flight(read);

  $effect(() => {
    load();
    const off = onLive((m) => {
      if (m.type === 'journal' && m.data.kind === 'raw.lost') load();
    });
    return () => {
      off();
      load.cancel();
    };
  });
</script>

<div class="row">
  <strong>Сырой журнал:</strong>
  {#if st}
    <span>в очереди {st.queued}</span>
    <span>· потери: {#if st.lost.length}{st.lost.map((l) => `${l.venue}/${l.kind} ${l.lost}`).join(', ')}{:else}нет{/if}</span>
    <span>· ответы узла: поставлено {st.node_enqueue.count}, постановка ср. {st.node_enqueue.avg_us.toFixed(1)} мкс, макс. {st.node_enqueue.max_us.toFixed(1)} мкс</span>
  {/if}
  <button class="quiet" onclick={() => load()}>Обновить</button>
</div>
<ErrorText text={error} />
