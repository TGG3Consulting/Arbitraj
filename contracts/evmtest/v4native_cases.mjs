// Файл: contracts/evmtest/v4native_cases.mjs
// Что делает: решение 584 (Б) — сценарии защиты исполнителя v7 (сборка с текстами откатов, логика = код в сети):
//   P1) обратный вызов: посторонний и владелец зовут unlockCallback фронта с «нативными» данными (≥ 324 байт, слово
//       currency0 = 0 → модуль) — «pool»; модуль напрямую — «pool»; короткие данные (→ движок) — «pool»; lockAcquired с
//       теми же данными (→ модуль, дополнение И) — «pool»; чужой селектор с теми же данными — откат;
//   P2) хеш: менеджер шага зовёт колбэк данными с одним изменённым байтом (fixtures/NativeFakeManager.sol) — «pool»;
//   P3) повтор: крючок нативного пула (fixtures/ReenterHook.sol, BEFORE_SWAP) трижды пробует войти в исполнитель
//       (unlockCallback и lockAcquired с данными шага → модуль, uniswapV3SwapCallback → движок) — все отказаны, обмен прошёл;
//   P4) крючок отклоняет: официальный DeltaReturningHook забирает выход больше обмена — модуль «out»;
//   P5) токены шага не валюты ключа (ETH → COIN по ключу ETH/USDT) — модуль «key»;
//   P6) `locked` цел: владелец — контракт OwnerProxy, монета пула — ReentrantToken; при выплате выхода модулем (после
//       withdraw / settle с записью bnbFrom) токен из transfer зовёт execute от имени владельца — откат «lock», внешний
//       обмен прошёл (модуль не затёр transient-слот, который `locked` делит с `bnbFrom`).
// Кто вызывает: contracts/evmtest/v4native.mjs.
// От чего зависит: lib.mjs, world.mjs, v4native_env.mjs, fixtures/{NativeFakeManager, ReenterHook, OwnerProxy,
//   ReentrantToken}.sol, vendor/v4-core (DeltaReturningHook).
// Настройки: нет.
import { Interface } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';
import * as N from './v4native_env.mjs';

const { check, must, view, coder } = L;
const { E18, OWNER, LP, OTHER, ERC20 } = W;
const CB = ['uint8', 'address', 'address', 'uint256', 'address', 'bytes'];
const MAX = 2n ** 255n;

/// Текст Error(string) из данных отката (пусто — null). Ошибок нет.
function reason(hex) {
  if (!hex || !hex.startsWith('0x08c379a0')) return null;
  return coder.decode(['string'], '0x' + hex.slice(10))[0];
}

export async function cases(art) {
  const e = await N.env(art);
  const { c, ex, pm, lp, usdt, coin, weth, kU } = e;
  const F = new Interface(['function unlockCallback(bytes)', 'function lockAcquired(bytes)']);
  // P1: данные шага продажи ETH по ключу ETH/USDT (слово currency0 = 0 на [292:324]).
  const data = coder.encode(CB, [N.UNI_V4, weth, usdt, E18, OWNER, coder.encode([N.V4KEY], [kU])]);
  const unlock = F.encodeFunctionData('unlockCallback', [data]);
  check((unlock.length - 2) / 2 >= 324 && BigInt('0x' + unlock.slice(2 + 584, 2 + 648)) === 0n, 'P1: данные колбэка ≥ 324 байт, [292:324] = 0');
  for (const who of [OTHER, OWNER]) {
    const r = await L.call(c, who, ex, unlock);
    check(!r.ok && r.reason === 'pool', `P1: ${who === OWNER ? 'владелец' : 'посторонний'} зовёт unlockCallback с нативным ключом — «pool» (модуль)`);
  }
  const direct = await L.call(c, OTHER, e.mod, unlock);
  check(!direct.ok && direct.reason === 'pool', 'P1: модуль напрямую — «pool»');
  const short = await L.call(c, OTHER, ex, F.encodeFunctionData('unlockCallback', ['0x']));
  check(!short.ok && short.reason === 'pool', 'P1: короткие данные — движку, «pool»');
  const lock = await L.call(c, OTHER, ex, F.encodeFunctionData('lockAcquired', [data]));
  check(!lock.ok && lock.reason === 'pool', 'P1: lockAcquired с теми же данными (модуль) — «pool»');
  const other = await L.call(c, OTHER, ex, '0xdeadbeef' + unlock.slice(10));
  check(!other.ok, 'P1: чужой селектор с нативными данными — откат (движку, функции нет)');

  // P2: подмена данных менеджером шага.
  const fake = await L.deploy(c, LP, N.NFAKE);
  const f = await L.call(c, OWNER, ex, N.exe(art, weth, E18, usdt, 0n, [N.uniStep(fake, kU, weth, usdt)]));
  check(!f.ok && f.reason === 'pool', 'P2: менеджер шага зовёт колбэк не теми данными — «pool»');

  // P3: крючок повторного входа на нативном пуле ETH/COIN.
  const rh = await N.hookAt(c, await L.deploy(c, LP, N.RH), '0x' + '22'.repeat(18) + '0080');
  const kh = N.v4Key(N.ZERO, coin, rh);
  await N.pool(c, pm, lp, kh, 10n, 1n);
  const amt = E18 / 10n;
  const step = N.uniStep(pm, kh, weth, coin);
  await must(c, LP, rh, N.RH.abi, 'setTarget', [ex, coder.encode(CB, [N.UNI_V4, weth, coin, amt, OWNER, step[5]])]);
  const re = await L.call(c, OWNER, ex, N.exe(art, weth, amt, coin, 1n, [step]));
  check(re.ok && BigInt(await view(c, rh, N.RH.abi, 'tries')) === 3n, 'P3: крючок трижды пытался войти (колбэк с данными шага → модуль, lockAcquired, V3) — отказано, обмен прошёл');
  check(await N.empty(e, [ex, e.eng, e.mod]), 'P3: на исполнителе пусто');

  // P4: официальный DeltaReturningHook (beforeSwap 0x80 | afterSwap 0x40 | returns-delta 0x08 | 0x04 = 0xcc).
  const dh = await N.hookAt(c, await L.deploy(c, LP, N.DRHOOK, ['address'], [pm]), '0x' + '33'.repeat(18) + '00cc');
  const kd = N.v4Key(N.ZERO, usdt, dh);
  await N.pool(c, pm, lp, kd, 600n, 1n);
  await must(c, LP, dh, N.DRHOOK.abi, 'setDeltaUnspecifiedAfterSwap', [50n * E18]);
  const out = await L.call(c, OWNER, ex, N.exe(art, weth, E18 / 100n, usdt, 0n, [N.uniStep(pm, kd, weth, usdt)]));
  check(!out.ok && out.reason === 'out', 'P4: крючок забирает выход больше обмена — модуль «out»');

  // P5: токены шага не валюты ключа.
  const key = await L.call(c, OWNER, ex, N.exe(art, weth, E18, coin, 0n, [N.uniStep(pm, kU, weth, coin)]));
  check(!key.ok && key.reason === 'key', 'P5: ETH → COIN по ключу ETH/USDT — модуль «key»');

  await lockedIntact(e, art);
}

/// P6: замок `locked` движка цел после записи bnbFrom модулем.
async function lockedIntact(e, art) {
  const { c, pm, lp, weth } = e;
  const P = await L.deploy(c, OWNER, W.OWN);
  const IP = new Interface(W.OWN.abi);
  const created = await must(c, OWNER, P, W.OWN.abi, 'deploy', ['0x' + art.front.bin + coder.encode(['address'], [weth]).slice(2)]);
  const exP = IP.decodeFunctionResult('deploy', created.ret)[0];
  check((await view(c, exP, art.front.abi, 'owner')).toLowerCase() === P.toLowerCase(), 'P6: владелец исполнителя — контракт OwnerProxy');
  const t = await L.deploy(c, LP, W.RE, ['uint256'], [MAX]);
  await must(c, LP, t, W.RE.abi, 'transfer', [lp, 10n ** 27n]);
  const kr = N.v4Key(N.ZERO, t);
  await N.pool(c, pm, lp, kr, 10n, 1n);
  const run = (to, d) => IP.encodeFunctionData('run', [to, d]);
  await must(c, OWNER, P, W.OWN.abi, 'run', [weth, new Interface(N.WETH9_ABI).encodeFunctionData('deposit')], 10n * E18);
  await must(c, OWNER, P, W.OWN.abi, 'run', [weth, new Interface(ERC20.abi).encodeFunctionData('approve', [exP, MAX])]);
  const step = N.uniStep(pm, kr, weth, t);
  await must(c, OWNER, t, W.RE.abi, 'armSwallow', [P, run(exP, N.exe(art, weth, 1n, t, 0n, [step]))]);
  const r = await L.call(c, OWNER, P, run(exP, N.exe(art, weth, E18, t, 1n, [step])));
  const inner = reason(await view(c, t, W.RE.abi, 'lastRet'));
  check(r.ok && inner === 'lock', `P6: повторный execute от владельца из transfer выхода модуля — «lock» (внешний обмен прошёл; ${inner})`);
}
