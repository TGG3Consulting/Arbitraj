# Запись решения 581 (П3): newton_D контракта StableswapMath (v0.1.0 0x7983…2e51 и v0.1.1 0xbfdd…ea13) на A, gamma и балансах
# (по price_scale) настоящих cryptopool YieldBasis на блоке H. Рампы A ни у одного из них не было (initial_A_gamma_time = 0),
# поэтому ветка рампы сверяется прямым вызовом MATH. Только чтение; rpc.py — из ../qpause_581_llamma.
import json,gzip,hashlib,sys
sys.path.insert(0,'../qpause_581_llamma')
from rpc import *
POOLS=['0xd9ff8396554a0d18b2cfbec53e1979b7ecce8373','0x83f24023d15d835a213df24fd309c47dab5beb32','0xf1f435b05d255a5dbde37333c0f61da6f69c6127',
       '0x6e5492f8ea2370844ee098a56dd88e1717e4a9c2','0x313698667d7fdd6789a9bc70821309ff891e729a','0x862cb4e988fb66e72f128d1183829f8c05b6c6a0',
       '0x4f52c3a81e33521e5a9a47fd9d3be475d2279c2e','0x656341ef90b622c6634e0573772ffb7f3669b9f3']
H=int(rpc('eth_blockNumber',[]),16)-3; blk=rpc('eth_getBlockByNumber',[hex(H),False]); tag={'blockHash':blk['hash'],'requireCanonical':True}
out={'source':URL+' (только чтение)','block':H,'hash':blk['hash'],'pools':[]}; n=lambda x:int(x,16)
for p in POOLS:
    g=batch([call(p,sel(f),tag) for f in ('A()','gamma()','price_scale()','precisions()','MATH()','initial_A_gamma_time()','future_A_gamma_time()','last_timestamp()')]
            +[call(p,sel('balances(uint256)')+enc_u(i),tag) for i in (0,1)])
    pr=[int(g[3][2:66],16),int(g[3][66:130],16)]; xp=[n(g[8])*pr[0], n(g[9])*n(g[2])*pr[1]//10**18]
    d=rpc('eth_call',[{'to':'0x'+g[4][-40:],'data':'0x'+sel('newton_D(uint256,uint256,uint256[2],uint256)')+enc_u(n(g[0]))+enc_u(n(g[1]))+enc_u(xp[0])+enc_u(xp[1])+enc_u(0)},tag])
    out['pools'].append({'cryptopool':p,'math':'0x'+g[4][-40:],'A':g[0],'gamma':g[1],'price_scale':g[2],'precisions':g[3],'balances':g[8:10],
                         'initial_A_gamma_time':g[5],'future_A_gamma_time':g[6],'last_timestamp':g[7],'newton_D':d})
name=f'yb_newton_{H}.json.gz'
with gzip.GzipFile(name,'wb',mtime=0) as f: f.write(json.dumps(out,sort_keys=True).encode())
print(name,[isinstance(p['newton_D'],str) for p in out['pools']])
