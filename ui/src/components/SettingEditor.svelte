<!--
  Файл: ui/src/components/SettingEditor.svelte
  Что делает: значение одной настройки в одной области — показ («не задано», если нет), ввод,
    «Сохранить» и «Очистить» (PUT /api/settings; value:null — очистить). Ошибка бэкенда — как есть.
    Ввод по виду значения: Bool — кнопки «да»/«нет»; TextList — галочки из options или список через запятую;
    Integer — число (не целое уходит как текст, бэкенд объяснит ошибку), верхняя граница def.max проверяется
    до отправки; Decimal — строкой (без потери точности); Choice — выбор из def.choices (русские подписи);
    Address — адрес BSC, формат 0x + 40 шестнадцатеричных знаков проверяется до отправки (окончательно — бэкенд);
    AddressList — адреса BSC через запятую, формат каждого проверяется так же;
    остальное — текст. Значения по умолчанию нет: поле показывает текущее значение или пусто.
    Правка идёт от значения, которое было при её начале (compare в PUT): его успели изменить — запись не уходит, показано
    новое и вопрос «поверх или оставить» (решение 604).
    Решение 242: inherited — что действует, пока значение области не задано (строки «площадка · направление»).
  Кто вызывает: components/SettingCard.svelte, pages/Notifications.svelte, pages/Venues.svelte.
  От чего зависит: lib/settings.svelte.js, lib/labels.js, components/ErrorText.svelte.
  Настройки: любая — по описанию из схемы.
-->
<script>
  import { uniq } from '../lib/uniq.js';
  import { store, valueKey, setValue, reload } from '../lib/settings.svelte.js';
  import { takePrefill } from '../lib/firstRun.svelte.js';
  import { showValue, choiceLabel } from '../lib/labels.js';
  import ErrorText from './ErrorText.svelte';

  /**
   * def — описание из схемы; scope — {kind, id?}; label — подпись области; options — варианты для TextList;
   * only — для Choice: какие из def.choices показать (например способы, которые есть у канала); null — все;
   * inherited — решение 242: текст «что действует», пока значение не задано ('' — не показывать);
   * unset — решение 628: чем показать незаданное значение вместо «не задано» ('' — «не задано»).
   */
  let { def, scope, label = '', options = null, only = null, inherited = '', unset = '' } = $props();

  const current = $derived(store.values[valueKey(def.name, scope)]);

  /**
   * Советуемое значение из «Первого запуска» — один раз при создании поля (как «не сохранено»): настройка ещё не
   * задана или владелец сам выбрал «отличающиеся» (over, решение 604). Для Bool показывается предложенное значение, оператор сохраняет его кнопкой.
   */
  function seedDraft() {
    const suggested = takePrefill(def.name, scope);
    const set = store.values[valueKey(def.name, scope)] !== undefined;
    if (suggested === undefined || (set && !suggested.over)) return null;
    const v = suggested.value;
    return def.kind === 'Bool' ? ({ да: 'true', нет: 'false' }[v] ?? v) : v;
  }

  let draft = $state(seedDraft());
  let picked = $state(null);
  /** Значение (JSON), от которого начата правка; у предзаполненного черновика — при открытии формы. */
  let base = seedBase();
  /** Правка, которую остановило чужое изменение: {value} — что хотели записать; null — нет. */
  let conflict = $state(null);
  let error = $state('');
  let busy = $state(false);

  /** Текущее значение как JSON (не задано — null). */
  function json() {
    return JSON.stringify(store.values[valueKey(def.name, scope)] ?? null);
  }
  function seedBase() {
    return json();
  }

  /** Начало правки запоминает, от какого значения она идёт; продолжение — не меняет. */
  function begin() {
    if (draft === null && picked === null) base = json();
  }
  function type(text) {
    begin();
    draft = text;
  }

  /** Текущее значение в виде текста для поля ввода. */
  const raw = $derived(
    current === undefined ? '' : Array.isArray(current) ? current.join(', ') : String(current),
  );
  const chosen = $derived(picked ?? (Array.isArray(current) ? current : []));

  // Формат адреса EVM (20 байт в hex) — задан самим протоколом, не настройка (docs/CODING_STANDARDS.md).
  const ADDRESS = /^0x[0-9a-fA-F]{40}$/;

  /**
   * Проверка до отправки — только то, что задано схемой (def.max) или форматом протокола (адрес).
   * Принимает: значение. Возвращает: причину по-русски или ''.
   */
  function precheck(value) {
    if (def.kind === 'Integer' && typeof value === 'number' && def.max != null && value > def.max) {
      return `Значение ${value} больше допустимого ${def.max}`;
    }
    if (def.kind === 'AddressList') {
      const bad = value.find((a) => !ADDRESS.test(a));
      if (bad !== undefined) return `«${bad}» — не адрес сети BSC (0x и 40 шестнадцатеричных знаков)`;
    }
    if (def.kind === 'Address' && !ADDRESS.test(value)) {
      return `«${value}» — не адрес сети BSC (0x и 40 шестнадцатеричных знаков)`;
    }
    return '';
  }

  /** Текст поля → значение для бэкенда по виду настройки. */
  function parse(text) {
    const t = text.trim();
    if (def.kind === 'Integer') return /^\d+$/.test(t) ? Number(t) : t;
    if (def.kind === 'TextList' || def.kind === 'AddressList') return t ? t.split(',').map((s) => s.trim()).filter(Boolean) : [];
    return t;
  }

  /**
   * Сохраняет значение (null — очистить), только если заданное не изменили с начала правки. Изменили — вопрос человеку.
   * Несовпадение на бэкенде — 400 без записи (api/settings.rs compare): значения перечитываются, и видно, что изменилось.
   * Прочая ошибка бэкенда показывается под полем.
   */
  async function save(value) {
    error = value === null ? '' : precheck(value);
    if (error) return;
    begin();
    if (json() !== base) return void (conflict = { value });
    busy = true;
    try {
      await setValue(def.name, scope, value, JSON.parse(base));
      leave();
    } catch (e) {
      if (e.status === 400) await reload();
      if (json() !== base) conflict = { value };
      else error = e.message;
    }
    busy = false;
  }

  /** Записать своё поверх показанного нового значения: сверка — уже с ним. */
  function over() {
    const { value } = conflict;
    conflict = null;
    base = json();
    save(value);
  }

  /** Бросить правку: остаётся то, что задано. */
  function leave() {
    draft = null;
    picked = null;
    conflict = null;
  }

  /** Переключает вариант списка в черновике. */
  function toggle(opt) {
    begin();
    picked = chosen.includes(opt) ? chosen.filter((o) => o !== opt) : [...chosen, opt];
  }
</script>

<div class="editor">
  {#if label}<span class="scope">{label}</span>{/if}
  <!-- Необязательная (def.optional) не задана — не «пробел», а выключенная часть функции (описание — ниже). -->
  <span class={current === undefined ? (def.optional || inherited || unset ? 'muted' : 'unset') : 'value'}>
    {current === undefined ? unset || (def.optional ? 'не задано (необязательная)' : 'не задано') : def.kind === 'Choice' ? choiceLabel(current, def.name) : showValue(current)}
  </span>
  {#if current === undefined && inherited}<span class="muted">→ действует {inherited}</span>{/if}
  {#if def.kind === 'Integer' && def.max != null}<span class="muted">не больше {def.max}</span>{/if}
  {#if def.kind === 'Bool'}
    {#if draft === 'true' || draft === 'false'}<span class="muted">Предложено {draft === 'true' ? 'да' : 'нет'}</span>{/if}
    <button disabled={busy || current === true} onclick={() => save(true)}>да</button>
    <button disabled={busy || current === false} onclick={() => save(false)}>нет</button>
  {:else if def.kind === 'Choice'}
    <select value={draft ?? current ?? ''} onchange={(e) => type(e.currentTarget.value)}>
      <option value="" disabled>— выбрать —</option>
      {#each uniq(def.choices.filter((c) => !only || only.includes(c))) as c (c)}<option value={c}>{choiceLabel(c, def.name)}</option>{/each}
    </select>
    <button disabled={busy || draft === null || draft === current} onclick={() => save(draft)}>Сохранить</button>
  {:else if def.kind === 'TextList' && options}
    {#each uniq(options) as opt (opt)}
      <label class="inline"><input type="checkbox" checked={chosen.includes(opt)} onchange={() => toggle(opt)} />{opt}</label>
    {:else}
      <span class="muted">нет вариантов</span>
    {/each}
    <button disabled={busy || picked === null} onclick={() => save(picked)}>Сохранить</button>
  {:else}
    <input
      value={draft ?? raw}
      oninput={(e) => type(e.currentTarget.value)}
      placeholder={def.kind === 'TextList' ? 'через запятую' : def.kind === 'AddressList' ? '0x…, 0x… через запятую' : def.kind === 'Address' ? '0x…' : def.unit}
      class:addr={def.kind === 'Address' || def.kind === 'AddressList'}
      onkeydown={(e) => e.key === 'Enter' && draft !== null && save(parse(draft))}
    />
    <button disabled={busy || draft === null} onclick={() => save(parse(draft))}>Сохранить</button>
  {/if}
  {#if draft !== null || picked !== null}<span class="muted">не сохранено</span>{/if}
  <button class="quiet" disabled={busy || current === undefined} onclick={() => save(null)}>Очистить</button>
</div>
{#if conflict}
  <p class="err" role="alert">
    Пока вы правили, значение изменили: сейчас <strong>{current === undefined ? 'не задано' : showValue(current)}</strong>.
    Ваше — <strong>{conflict.value === null ? 'очистить' : showValue(conflict.value)}</strong> — не записано.
    <button disabled={busy} onclick={over}>Записать моё поверх</button>
    <button disabled={busy} onclick={leave}>Оставить новое</button>
  </p>
{/if}
<ErrorText text={error} />
