// Решение 580: карточка CREATE адаптера RouterLedgerAdapter (contracts/RouterLedgerAdapter.sol) для DEX вида
// v2_router_ledger / v2_router_ledger_v5 (SashimiSwap в Ethereum). Карточку собирает scripts/router_ledger_manifest.py,
// работа CI router-ledger-card сверяет её со сборкой solc. Конструктор: фабрика, Router02 (держатель учёта), хранилище
// vault Router02 и хеш кода Router02. Порядок владельца: вид наблюдения → dex.module_runtime_hashes = хеш карточки →
// разместить → «Сохранить адрес модуля» пишет адаптер в dex.router и вид v2_router_ledger_v5 (MarketModuleDeploy.svelte).
// Вызывает: lib/singleFactoryDeploy.js (loadSingleFactory, checkSingleFactory, checkSingleFactoryModule).
import {runtimeKeccak} from './uniswapV1Deploy.js';

const address=/^0x[0-9a-f]{40}$/;
const hash=/^0x[0-9a-f]{64}$/;
const same=(left,right)=>typeof left==='string' && left.toLowerCase()===right;
const word=a=>a.slice(2).padStart(64,'0');
/** Вид профиля DEX класса RouterLedger (наблюдение или шаг). */
export const ledgerKind=kind=>kind==='v2_router_ledger' || kind==='v2_router_ledger_v5';
/** У вида наблюдения dex.router — Router02, а не модуль: размещение адаптера не заблокировано. */
export const ledgerPlaced=(kind,router)=>kind==='v2_router_ledger' ? null : router;

/** Профиль DEX и карточка совпадают: фабрика, код Router02, Router02 вида наблюдения, допустимый код адаптера,
 *  аргументы конструктора и SHA-256 кода создания. Принимает: настройки, карточку, SHA-256. Ошибка — текст. */
export async function loadRouterLedger(settings,plan,sha){
  if(!ledgerKind(settings.kind) || plan.kind!=='v2_router_ledger_v5' || plan.chainId!==1 || String(settings.chainId)!=='1' ||
      ![plan.factory,plan.router,plan.vault].every(a=>address.test(a)) || !hash.test(plan.routerHash) ||
      !hash.test(plan.runtimeKeccak) || !hash.test(plan.sourceBlock) || !same(settings.market,plan.factory) ||
      !same(settings.routerHash,plan.routerHash) || (settings.kind==='v2_router_ledger' && !same(settings.officialRouter,plan.router)) ||
      !settings.hashes?.some(h=>same(h,plan.runtimeKeccak))) throw Error('Профиль RouterLedger и архив размещения расходятся.');
  if(!plan.data.endsWith(word(plan.factory)+word(plan.router)+word(plan.vault)+plan.routerHash.slice(2)) ||
      await sha(plan.data)!==plan.creationSha256) throw Error('Изменился код создания адаптера или аргументы конструктора.');
  return plan;
}

/** На каноническом блоке: код фабрики есть, keccak кода Router02 = хешу карточки, Router02.vault() = хранилищу карточки
 *  (те же условия проверяет конструктор адаптера). Принимает: кошелёк, карточку, блок. Ошибка — текст. */
export async function checkRouterLedger(provider,plan,at){
  if(at?.requireCanonical!==true || !hash.test(at.blockHash)) throw Error('Нужен канонический блок выбранной сети.');
  const [factory,router,vault]=await Promise.all([
    provider.request({method:'eth_getCode',params:[plan.factory,at]}),
    provider.request({method:'eth_getCode',params:[plan.router,at]}),
    provider.request({method:'eth_call',params:[{to:plan.router,data:'0xfbfa77cf'},at]}),
  ]);
  if(typeof factory!=='string' || factory.length<=2) throw Error('Код фабрики отсутствует.');
  if(runtimeKeccak(router)!==plan.routerHash) throw Error('Изменился проверенный код Router02.');
  if(typeof vault!=='string' || vault.toLowerCase()!=='0x'+word(plan.vault)) throw Error('Router02 привязан к другому хранилищу.');
}

/** Размещённый адаптер отвечает ROUTER() адресом Router02 карточки (тот же вызов сверяет бот: pools/ledger_state.rs).
 *  Принимает: кошелёк, карточку, адрес модуля, блок. Ошибка — текст. */
export async function checkRouterLedgerModule(provider,plan,module,at){
  const reply=await provider.request({method:'eth_call',params:[{to:module,data:'0x32fe7b26'},at]});
  if(typeof reply!=='string' || reply.toLowerCase()!=='0x'+word(plan.router)) throw Error('Размещённый адаптер привязан к другому Router02.');
}
