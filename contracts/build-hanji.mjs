// Builds a standalone execution contract with the compiler in contracts/package-lock.json.
// The original ArbExecutor and its versioned artifacts use their existing independent build.
import { readFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import solc from 'solc';

const output = process.argv[2];
if (!output) throw new Error('Expected an artifact directory');
const name = process.argv[3] ?? 'HanjiExecutor';
if (!['BaseStonkWallet','StelaxisSlotWallet','PropSlotVenueAdapter','HanjiExecutor', 'FermiSlotExecutor', 'SolidlyV3Executor', 'ElfomoExecutor', 'BasePmmExecutor', 'PmmExecutor', 'FraxswapAdapter', 'OasisSwapAdapter', 'EtherVistaAdapter','MemeboxAdapter','BunnySwapAdapter','CandySwapAdapter','MintClubAdapter','CarbonWallet','RubiconClassicWallet','EulerSwapWallet','StabullAdapter','UniswapV1Adapter','MooniswapWallet','MotoswapWallet','BancorV3Adapter','BancorLegacyAdapter','AktionariatWallet','BalancerV1Adapter','YieldBasisAdapter','AntfarmWallet','AntfarmOutputWallet','TempleAdapter','SurgeAdapter','SafeSwapAdapter','DegenSwapAdapter','BundlesSwapAdapter','O1NativeAdapter','BaseNativeMarkets','UmbraeAdapter','YumyumAdapter','BluedexAdapter','VvsV3Adapter','CommunityV3Adapter','ShibaswapV2Adapter','AlgebraRouterWallet','BopCashWallet','BopAmmWallet','BopCashPathProbe','DagrowAdapter','PendleMarketAdapter','MaverickV1Adapter','NativeRfqAdapter','ZeroExWallet','GladiusInventory','LlammaWallet','TextileWallet','DefiPlazaWallet','RaindexWallet','RaindexCashWallet','AngstromWallet','DexalotWallet','FluidDexLiteWallet','AirSwapWallet','AmmalgamWallet','AmbientWallet','AquaStrategyWallet','EmpireWallet','EpsilonWallet','EpsilonApiWallet','IntegralSizeAdapter','PropVenueAdapter','RouterLedgerAdapter','NablaModule','BrownFiModule','CloberV1Module','LighterV1Module','MangroveModule','RingAdapter'].includes(name)) throw new Error('Unknown executor');
const file = name + '.sol';
const root = import.meta.dirname; // Решение 610: модули, которые размещает бот, — с именами и местами immutable (exec/module/code.rs).
const BOT = ['NablaModule','BrownFiModule','CloberV1Module','LighterV1Module','MangroveModule','O1NativeAdapter','EtherVistaAdapter','RingAdapter'];
const files = name === 'BopCashWallet' ? [file,'BopAmmWallet.sol'] : name === 'PropSlotVenueAdapter' ? [file,'PropVenueAdapter.sol','IPools.sol'] : name === 'BaseNativeMarkets' ? [file, 'BaseNativeSettlement.sol', 'IPools.sol'] : name === 'BasePmmExecutor' ? [file, 'IBasePmm.sol', 'BaseNativeV3.sol', 'BaseVirtuals.sol'] : name === 'PmmExecutor' ? [file, 'IBasePmm.sol'] : ['YumyumAdapter','BluedexAdapter','VvsV3Adapter','CommunityV3Adapter','ShibaswapV2Adapter','DagrowAdapter','PendleMarketAdapter'].includes(name) ? [file, 'RegisteredV3Adapter.sol', 'IPools.sol'] : ['NablaModule','BrownFiModule','CloberV1Module','LighterV1Module','MangroveModule','FluidDexLiteWallet','AmbientWallet','EulerSwapWallet','StabullAdapter','UniswapV1Adapter','MooniswapWallet','MotoswapWallet','BancorV3Adapter','BancorLegacyAdapter','AktionariatWallet','BalancerV1Adapter','YieldBasisAdapter','PropVenueAdapter','MaverickV1Adapter','UmbraeAdapter','O1NativeAdapter','BundlesSwapAdapter'].includes(name) ? [file,'IPools.sol'] : name==='DegenSwapAdapter' ? [file,'SafeSwapAdapter.sol'] : name==='AntfarmOutputWallet' ? [file,'AntfarmWallet.sol'] : [file];
const input = {
  language: 'Solidity',
  sources: Object.fromEntries(files.map((path) => [path, { content: readFileSync(join(root, path), 'utf8').replace(/^\uFEFF/, '') }])),
  settings: {
    optimizer: { enabled: true, runs: 200 }, viaIR: true, evmVersion: 'cancun',
    outputSelection: { '*': { '*': ['abi', 'evm.bytecode.object', 'evm.deployedBytecode.object', 'evm.deployedBytecode.immutableReferences', 'storageLayout'], ...(['PmmExecutor','RouterLedgerAdapter',...BOT].includes(name) ? { '': ['ast'] } : {}) } },
  },
};
const result = JSON.parse(solc.compile(JSON.stringify(input)));
for (const error of (result.errors ?? [])) {
  if (error.severity === 'error') throw new Error(error.formattedMessage);
}
const contract = result.contracts[file][name];
if (!contract.evm.deployedBytecode.object || contract.evm.deployedBytecode.object.length / 2 > 24576)
  throw new Error(name + ' exceeds the EVM contract size limit or is empty');
// PmmExecutor (решение 511) и RouterLedgerAdapter (решение 580): имена immutable по AST — карточка размещения подставляет значение каждой роли по имени.
const immutableNames = {};
const walk = (node) => {
  if (!node || typeof node !== 'object') return;
  if (node.nodeType === 'VariableDeclaration' && node.mutability === 'immutable') immutableNames[node.id] = node.name;
  for (const value of Object.values(node)) Array.isArray(value) ? value.forEach(walk) : walk(value);
};
if (['PmmExecutor','RouterLedgerAdapter',...BOT].includes(name)) walk(result.sources[file].ast);
mkdirSync(output, { recursive: true });
writeFileSync(join(output, name + '.json'), JSON.stringify({
  solc: solc.version(), abi: contract.abi, creation: contract.evm.bytecode.object,
  runtime: contract.evm.deployedBytecode.object, storage: contract.storageLayout.storage,
  ...(['PmmExecutor','RouterLedgerAdapter',...BOT].includes(name) ? { immutableNames } : {}),
  ...(['PmmExecutor','BaseStonkWallet','StelaxisSlotWallet','FraxswapAdapter','OasisSwapAdapter','EtherVistaAdapter','MemeboxAdapter','BunnySwapAdapter','CandySwapAdapter','MintClubAdapter','CarbonWallet','RubiconClassicWallet','EulerSwapWallet','StabullAdapter','UniswapV1Adapter','MooniswapWallet','MotoswapWallet','BancorV3Adapter','BancorLegacyAdapter','AktionariatWallet','BalancerV1Adapter','YieldBasisAdapter','AntfarmWallet','AntfarmOutputWallet','TempleAdapter','SurgeAdapter','SafeSwapAdapter','DegenSwapAdapter','BundlesSwapAdapter','O1NativeAdapter','BaseNativeMarkets','UmbraeAdapter','YumyumAdapter','BluedexAdapter','VvsV3Adapter','CommunityV3Adapter','ShibaswapV2Adapter','AlgebraRouterWallet','BopCashWallet','BopAmmWallet','DagrowAdapter','PendleMarketAdapter','MaverickV1Adapter','NativeRfqAdapter','ZeroExWallet','GladiusInventory','LlammaWallet','TextileWallet','DefiPlazaWallet','RaindexWallet','RaindexCashWallet','AngstromWallet','DexalotWallet','FluidDexLiteWallet','AirSwapWallet','AmmalgamWallet','AmbientWallet','AquaStrategyWallet','EmpireWallet','EpsilonWallet','EpsilonApiWallet','IntegralSizeAdapter','PropSlotVenueAdapter','PropVenueAdapter','RouterLedgerAdapter',...BOT].includes(name) ? { immutableReferences: contract.evm.deployedBytecode.immutableReferences } : {}),
}));
