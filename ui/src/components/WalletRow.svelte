<!--
  Файл: ui/src/components/WalletRow.svelte
  Что делает: карточка одного кошелька DEX (решение 132): имя, id и имя секрета ключа (ссылка на «Разблокировку» для
    замены), адрес (выводит адаптер из ключа) с «Копировать» или причина (секреты заблокированы, ключ не введён),
    строки маппинга, незавершённые сделки, BNB и USDT (GET /api/wallets/{id}/balances), «Проверить подключение»
    (POST /api/check/wallet/{id}), исполнитель ArbExecutor: адрес или «не развёрнут», «Развернуть исполнитель»
    (components/ExecutorDeploy.svelte), записать адрес уже развёрнутого (PUT /api/wallets/{id}/executor — только после
    проверки «код совпал, владелец — этот кошелёк»), версия исполнителя (решение 272: «v2» / «v1 — нативный BNB через
    форки не торгуется, переразверните» / «не сверена» — по коду в сети, поле executor_version; ревью 272 А1: у v2 —
    обёртка из конструктора executor_wrapped против dex.native_wrapped, не совпала — «BNB не идёт»; решение 395 (t181):
    «v3» — ещё шаги Uniswap V4 / PancakeSwap Infinity, у «v2» — подсказка «переразверните, чтобы смешанные с V4 /
    Infinity маршруты шли через исполнитель»; решение 399 (Н2): пока развёртывание запрещено — поле
    executor_deploy_refused: запись приёмки текущей сборки в сети кошелька не приняла класс шага или её нет, решение 461 —
    вместо призыва «нужен исполнитель v3; запись приёмки … — развёртывание закрыто», а кнопка «Развернуть исполнитель» недоступна с этой причиной; решение 400 — классы шага v3 и их
    приёмка по записи симуляции, поле executor_v3_classes, таблица в ExecutorDeploy); «Переименовать» (PATCH), «Удалить» (DELETE — бэкенд запрещает,
    пока кошелёк в маппинге или в незавершённой сделке; ключ из секретов не удаляется).
    Решение 432: площадок DEX две и больше (поле chains) — баланс, проверка и исполнитель по каждой сети
    (components/WalletChain.svelte); одна — карточка прежняя.
  Кто вызывает: components/WalletList.svelte.
  От чего зависит: lib/api.js, components/{CheckConnection,ExecutorDeploy,BorrowerDeploy,CopyAddr,ErrorText}.svelte.
  Настройки: нет.
-->
<script>
  import { get, put, request, seg } from '../lib/api.js';
  import { flight } from '../lib/flight.js';
  import { executorFeatures } from '../lib/walletExecutor.js';
  import CheckConnection from './CheckConnection.svelte';
  import HashflowQuote from './HashflowQuote.svelte';
  import ClipperQuote from './ClipperQuote.svelte';
  import TextileSource from './TextileSource.svelte';
  import SourcePrice from './SourcePrice.svelte';
  import TokenlonPrice from './TokenlonPrice.svelte';
  import AirSwapSource from './AirSwapSource.svelte';
  import ZeroExSource from './ZeroExSource.svelte';
  import NativeRfqSource from './NativeRfqSource.svelte';
  import BopAmmSource from './BopAmmSource.svelte';
  import FermiSource from './FermiSource.svelte';
  import HanjiSource from './HanjiSource.svelte';
  import RaindexSource from './RaindexSource.svelte';
  import DexalotSource from './DexalotSource.svelte';
  import ExecutorDeploy from './ExecutorDeploy.svelte';
  import BorrowerDeploy from './BorrowerDeploy.svelte';
  import CopyAddr from './CopyAddr.svelte';
  import ErrorText from './ErrorText.svelte';
  import WalletChain from './WalletChain.svelte';

  /** w — кошелёк из GET /api/wallets; dex — id площадки DEX; unlocked — секреты разблокированы; onchange. */
  let { w, dex, unlocked, onchange } = $props();
  const features = $derived(executorFeatures(w));
  let singletonNote = $derived(features.singleton
    ? '; шаги Uniswap V4 и PancakeSwap Infinity в коде есть — исполняются принятые классы и пулы, прошедшие пробу через этот исполнитель (таблица «Классы шага исполнителя»)'
    : `; шагов Uniswap V4 и PancakeSwap Infinity нет — маршрут, где они смешаны с другими DEX, этим кошельком не исполняется (${w.executor_deploy_refused ?? 'переразверните исполнитель'})`);

  let bal = $state(null);
  let error = $state('');
  let exec = $state('');

  /** Балансы BNB и USDT кошелька (signal — отмена). Ошибка — в bal.error; отмена — ничего. */
  async function read(signal) {
    try {
      bal = await get(`/api/wallets/${seg(w.id)}/balances`, signal);
    } catch (e) {
      if (!e.aborted) bal = { error: e.message };
    }
  }
  /** Один запрос в полёте (lib/flight.js); смена кошелька или уход — отмена. */
  const balances = flight(read);

  /** Выполняет запрос и перечитывает экран; ошибка — красным. */
  async function act(fn) {
    error = '';
    try {
      await fn();
      onchange?.();
    } catch (e) {
      error = e.message;
    }
  }

  const rename = () => {
    const name = prompt('Новое имя кошелька', w.name);
    if (name) act(() => request('PATCH', `/api/wallets/${seg(w.id)}`, { name }));
  };
  const remove = () => {
    if (confirm(`Удалить кошелёк «${w.name}»? Ключ останется в секретах — удалить его можно на «Разблокировке».`))
      act(() => request('DELETE', `/api/wallets/${seg(w.id)}`));
  };
  const setExec = (address) => act(() => put(`/api/wallets/${seg(w.id)}/executor`, { address }));

  $effect(() => {
    // Решение 432: две сети и больше — балансы читает строка каждой сети (WalletChain).
    if (unlocked && dex && !w.chains?.length) balances();
    return () => balances.cancel();
  });
</script>

<article class="card">
  <header>
    <strong>{w.name}</strong> <span class="muted">({w.id}{w.legacy ? ', перенос прежнего кошелька' : ''})</span>
    <button onclick={rename}>Переименовать</button>
    <button onclick={remove} disabled={w.rows.length > 0 || w.open_deals.length > 0}
      title={w.rows.length ? 'Кошелёк в маппинге — сначала отвяжите' : w.open_deals.length ? 'Кошелёк ведёт незавершённые сделки' : ''}>
      Удалить
    </button>
  </header>
  <p>Адрес:
    {#if w.address}<CopyAddr addr={w.address} />{:else}<span class="err">{w.address_error}</span>{/if}
  </p>
  <p class="muted">Ключ: секрет <a href={`#/unlock/${seg(w.secret)}`}><code>{w.secret}</code></a></p>
  <p>Маппинг: {w.rows.length ? w.rows.join(', ') : 'не привязан'}
    {#if w.open_deals.length}· незавершённые сделки: {w.open_deals.join(', ')}{/if}</p>
  {#if w.chains?.length}
    {#each w.chains as c (c.venue)}<WalletChain {w} {c} {unlocked} {onchange} />{/each}
  {:else}
  {#if bal}
    {#if bal.error}<p class="err">Балансы: {bal.error}</p>{/if}
    <p>Газ: {bal.bnb ?? '—'} · {bal.quote ?? 'USDT (venue.quote_asset не задана)'}: {bal.usdt ?? '—'}
      <button onclick={balances}>Обновить</button></p>
  {/if}
  <CheckConnection url={`/api/check/wallet/${seg(w.id)}`} />
  {#if w.address && dex}<DexalotSource venue={dex} trader={w.address} wallet={w.id} />{/if}
  {#if w.address && dex}<AirSwapSource venue={dex} trader={w.address} wallet={w.id} />{/if}
  {#if w.address && dex}<HanjiSource venue={dex} wallet={w.address} />{/if}
  {#if w.address && dex}<FermiSource venue={dex} wallet={w.address} />{/if}
  {#if w.address && dex}<BopAmmSource venue={dex} wallet={w.address} />{/if}
  {#if w.address && dex}<RaindexSource venue={dex} wallet={w.address} />{/if}
  {#if w.address && dex}<NativeRfqSource venue={dex} wallet={w.address} /><ZeroExSource venue={dex} wallet={w.address} />{/if}
  {#if w.address && dex}<HashflowQuote venue={dex} trader={w.address} />{/if}
  {#if w.address && dex && w.fynd}<SourcePrice venue={dex} trader={w.address} />{/if}
  {#if w.address && dex && w.zeroex}{#key [dex,w.id,w.address].join(':')}<SourcePrice venue={dex} trader={w.address} wallet={w.id} source="zeroex" label="0x" />{/key}{/if}
  {#if w.address && dex && w.swaap}<SourcePrice venue={dex} trader={w.address} wallet={w.id} source="swaap" label="Swaap" />{/if}
  {#if w.address && dex && w.renegade}<SourcePrice venue={dex} trader={w.address} wallet={w.id} source="renegade" label="Renegade" />{/if}
  {#if w.tristero}<p class="warn-text">Tristero: {w.tristero}</p>{/if}
  {#if w.address && dex && w.tokenlon}{#key [dex,w.id,w.address].join(':')}<TokenlonPrice markets={w.tokenlon_pairs ?? []} venue={dex} trader={w.address} wallet={w.id} />{/key}{/if}
  {#if w.address && dex && w.textile}<TextileSource venue={dex} trader={w.address} wallet={w.id} />{/if}
  {#if w.address && dex && w.kipseli}<SourcePrice venue={dex} trader={w.address} wallet={w.id} source="kipseli" label="Kipseli" />{/if}
  {#if w.address && dex && w.clipper}<ClipperQuote venue={dex} trader={w.address} wallet={w.id} />{/if}
  {#if w.address && dex && w.bopamm}<SourcePrice venue={dex} trader={w.address} wallet={w.id} source="bopamm" label="bopAMM" />{/if}
  {#if w.address && dex}
    {#each (w.prop_sources ?? []) as source}
      <SourcePrice venue={dex} trader={w.address} wallet={w.id} source={'lambda:' + source} label={source} slotBuilders={w.prop_builders?.[source] ?? []} />
    {/each}
  {/if}

  <h4>Исполнитель ArbExecutor</h4>
  <p>{#if w.executor}<code>{w.executor}</code> <button onclick={() => setExec(null)}>Снять</button>{:else}не развёрнут{/if}</p>
  {#if w.executor}
    <!-- Решение 272: версия по коду в сети (сверка — «Проверить подключение» исполнителя, сделка, развёртывание). -->
    <!-- Ревью 272 (А1): у v2 — обёртка из конструктора; ≠ dex.native_wrapped — BNB через исполнитель не идёт. -->
    <p class={features.nativeOk ? 'ok' : 'warn-text'}>Версия: {#if features.nativeOk}{w.executor_version} — нативная монета идёт через исполнитель (обёртка <code>{w.executor_wrapped}</code>){singletonNote}{:else if features.native}{w.executor_version}, но обёртка в исполнителе <code>{w.executor_wrapped ?? 'не прочитана'}</code> ≠ dex.native_wrapped <code>{w.native_wrapped ?? 'не задана'}</code> — нативная монета через исполнитель не идёт (ERC-20 — как обычно), переразверните при верной настройке{singletonNote}{:else if w.executor_version === 'v1'}v1 — нативная монета через форки не торгуется, переразверните{:else}не сверена — нажмите «Проверить подключение» исполнителя{/if}</p>
  {/if}
  {#if dex}<ExecutorDeploy venue={dex} wallet={w.id} executor={w.executor ?? null} refused={w.executor_deploy_refused} classes={w.executor_v3_classes ?? []} ondone={onchange} />{/if}
  {#if dex}<BorrowerDeploy venue={dex} wallet={w.id} flash={w.flash?.[dex] ?? null} ondone={onchange} />{/if}
  <form class="inline" onsubmit={(e) => { e.preventDefault(); setExec(exec); exec = ''; }}>
    <input bind:value={exec} placeholder="адрес уже развёрнутого исполнителя (0x…)" />
    <button disabled={!exec}>Записать после проверки</button>
  </form>
  {/if}
  <ErrorText text={error} />
</article>
