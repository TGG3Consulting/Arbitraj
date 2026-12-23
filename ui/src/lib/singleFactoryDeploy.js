// Архивный CREATE фиксирует единственный аргумент конструктора и код соответствующей фабрики.
// MemeboxAdapter (contracts/MemeboxAdapter.sol) на Base размещается из профиля с видом memebox или memebox_v5:
// карточка всегда вида memebox_v5, после приёмки MarketModuleDeploy пишет dex.router и dex.kind = memebox_v5.
import {runtimeKeccak} from './uniswapV1Deploy.js';
// Решение 580: адаптер RouterLedger (SashimiSwap Ethereum) — свои аргументы и проверки (routerLedgerDeploy.js).
import {loadRouterLedger, checkRouterLedger, checkRouterLedgerModule} from './routerLedgerDeploy.js';

const address=/^0x[0-9a-f]{40}$/;
const hash=/^0x[0-9a-f]{64}$/;
const same=(left,right)=>typeof left==='string' && left.toLowerCase()===right;
const chainByKind={empire_module:1,shibaswap_v2_module:1,registered_uni_v3:8453,memebox_v5:8453,v2_router_ledger_v5:1};
// Вид профиля до приёмки → вид карточки (для Memebox сверка с квотером идёт только у memebox_v5).
const planKindOf={memebox:'memebox_v5',v2_router_ledger:'v2_router_ledger_v5'};
const planKind=kind=>planKindOf[kind] ?? kind;
export const singleFactory=kind=>Object.hasOwn(chainByKind,planKind(kind));
export async function loadSingleFactory(settings,plan,sha){
  if(plan.kind==='v2_router_ledger_v5') return loadRouterLedger(settings,plan,sha);
  if(!singleFactory(settings.kind) || plan.kind!==planKind(settings.kind) || plan.chainId!==chainByKind[plan.kind] ||
      String(settings.chainId)!==String(plan.chainId) || !address.test(plan.factory) || /^0x0+$/.test(plan.factory) ||
      !hash.test(plan.factoryHash) || !hash.test(plan.runtimeKeccak) || !hash.test(plan.sourceBlock) ||
      !same(settings.market,plan.factory) || !same(settings.factoryHash,plan.factoryHash) ||
      !settings.hashes?.some(h=>same(h,plan.runtimeKeccak))) throw Error('Профиль модуля и архив размещения расходятся.');
  if(!plan.data.endsWith(plan.factory.slice(2).padStart(64,'0')) || await sha(plan.data)!==plan.creationSha256)
    throw Error('Изменился код создания модуля или адрес фабрики.');
  return plan;
}

export async function checkSingleFactory(provider,plan,at){
  if(plan.kind==='v2_router_ledger_v5') return checkRouterLedger(provider,plan,at);
  if(at?.requireCanonical!==true || !hash.test(at.blockHash)) throw Error('Нужен канонический блок выбранной сети.');
  const code=await provider.request({method:'eth_getCode',params:[plan.factory,at]});
  if(runtimeKeccak(code)!==plan.factoryHash) throw Error('Изменился проверенный код фабрики.');
}

/** Размещённый MemeboxAdapter отвечает factory() адресом фабрики карточки (тот же вызов сверяет бот:
 *  pools/direct_module.rs verify_factory). Принимает: кошелёк, карточку, адрес модуля, канонический блок. Ошибка — текст. */
export async function checkSingleFactoryModule(provider,plan,module,at){
  if(plan.kind==='v2_router_ledger_v5') return checkRouterLedgerModule(provider,plan,module,at);
  if(plan.kind!=='memebox_v5') return;
  const word=await provider.request({method:'eth_call',params:[{to:module,data:'0xc45a0155'},at]});
  if(typeof word!=='string' || word.toLowerCase()!=='0x'+plan.factory.slice(2).padStart(64,'0'))
    throw Error('Размещённый модуль привязан к другой фабрике.');
}
