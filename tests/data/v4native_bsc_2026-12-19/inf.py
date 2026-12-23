import json,sys,time,hashlib,urllib.request,collections,re
sys.path.insert(0,"/tmp/big/bsc/inf")
from keccak_mod import keccak256
OUT="/tmp/big/bsc/inf/"; NODE="http://127.0.0.1:8545"
T0=time.time(); last=[0.0]; N=[0]
def rpc(m,p,t=30):
    dt=time.time()-last[0]
    if dt<0.2: time.sleep(0.2-dt)
    last[0]=time.time(); N[0]+=1
    d=json.dumps({"jsonrpc":"2.0","id":1,"method":m,"params":p}).encode()
    try: r=json.load(urllib.request.urlopen(urllib.request.Request(NODE,data=d,headers={"content-type":"application/json"}),timeout=t))
    except Exception as e: return None,"ошибка: "+str(e)[:100]
    return r.get("result"),((r.get("error") or {}).get("message"))
u=lambda x:int(x,16)
S=json.load(open(OUT+"settings_bsc.json"))
def g(i,k): return next((r["value"] for r in S if r["scope"].get("id")==i and r["name"]==k),None)
DEX={"uniswap-v4-bsc":dict(kind="uniswap_v4",name="Uniswap V4 BSC",init="0xdd466e674ea557f56295e2d0218a125ea4b4f0f6f3307b95f85e6110838d6438",swap="0x40e9cecb9f5f1f1c5b9c97dec2917b7ee92e57ba5563708daca94dd84ad7112f",hooks_word=2),
     "pancakeswap-infinity-clmm":dict(kind="infinity_cl",name="Infinity CL",init="0x426cc62fe6a33a40ba2788c2c87a9c34ee4582b95bc9fa5a7bb7ae70b750b99c",swap="0x04206ad2b7c0f463bff3dd4f33c5735b0f2957a351e4f79763a4fa9e775dd237",hooks_word=0),
     "pancakeswap-infinity-lbamm-bsc":dict(kind="infinity_bin",name="Infinity Bin",init="0xddfde5903015c0eb1671976c6c8f760f1328bec57f15286b6bdab2f955cab9c9",swap="0x3e8aae37f890eb1f9d63dd4d2062f3f0be757848a0f0760e4f3e53dad556e861",hooks_word=0)}
KEYS=["dex.universal_router","dex.universal_router_version","dex.permit2","dex.vault","dex.pool_manager"]
WBNB=g("bsc_dex","dex.native_wrapped")
for i,d in DEX.items():
    d["vals"]={k:g(i,k) for k in KEYS}; d["vals"]["dex.native_wrapped"]=WBNB
def newB():
    B=u(rpc("eth_blockNumber",[])[0]); h=rpc("eth_getBlockByNumber",[hex(B),False])[0]["hash"]; return B,h
res={}
# ---------- 33 + 35 на одном B
def codes_step():
    B,BH=newB(); BP={"blockHash":BH,"requireCanonical":True}; ur={}; files={}
    def one(a):
        r,e=rpc("eth_getCode",[a,BP]); pr,pe=rpc("eth_getProof",[a,[],BP])
        err=e or pe
        if err and re.search(r"state not available|missing trie node",err): raise RuntimeError(err)
        code=r[2:] if r and r!="0x" else ""
        h=("0x"+keccak256(bytes.fromhex(code)).hex()) if code else None
        return code,{"длина_байт":len(code)//2,"codeHash_getProof":(pr or {}).get("codeHash"),"keccak256_кода":h,"совпало":(h==(pr or {}).get("codeHash")) if code else None,"ошибка":err}
    cache={}
    for i,d in DEX.items():
        ur[i]={}
        for k,a in d["vals"].items():
            if a is None or not str(a).startswith("0x") or len(str(a))!=42: ur[i][k]=a; continue
            if a.lower() not in cache: cache[a.lower()]=one(a)
            ur[i][k]={"значение":a,**cache[a.lower()][1]}
    return B,BH,ur,cache
for attempt in range(4):
    try: B1,BH1,ur,cache=codes_step(); break
    except RuntimeError as e: print("повтор п.33/35 на новом B:",e); continue
else: ur=None
json.dump({"B":B1,"B_hash":BH1,"DEX":ur},open(OUT+"ur.json","w"),ensure_ascii=False,indent=1)
# п.35: файлы кода
names=[("wbnb",WBNB),("vault_infinity",DEX["pancakeswap-infinity-clmm"]["vals"]["dex.vault"]),("clpoolmanager",DEX["pancakeswap-infinity-clmm"]["vals"]["dex.pool_manager"]),("binpoolmanager",DEX["pancakeswap-infinity-lbamm-bsc"]["vals"]["dex.pool_manager"]),("poolmanager_uniswap_v4_bsc",DEX["uniswap-v4-bsc"]["vals"]["dex.pool_manager"])]
c35={}
for nm,a in names:
    code,info=cache[a.lower()]; fn=OUT+"code/"+nm+".hex"; open(fn,"w").write("0x"+code)
    c35[nm]={"адрес":a,**info,"sha256_файла":hashlib.sha256(("0x"+code).encode()).hexdigest()}
json.dump({"B":B1,"B_hash":BH1,"коды":c35},open(OUT+"code35.json","w"),ensure_ascii=False,indent=1)
print("п.33/35 готово, B =",B1,"запросов",N[0])
# ---------- 32: Initialize
B,BH=newB(); res["B_logs"]=B
coins=None
try:
    req=urllib.request.Request("http://127.0.0.1:8790/api/coins",headers={"Host":"127.0.0.1:8790"}); coins=json.load(urllib.request.urlopen(req,timeout=300))
except Exception as e: res["coins_error"]=str(e)[:100]
botc={k["asset"]["bsc_contract"].lower() for k in coins or [] if k["asset"].get("bsc_contract")}
inits={}; cap_t=time.time()
for i,d in DEX.items():
    pm=d["vals"]["dex.pool_manager"]; lo_lim=B-2_000_000; rows=[]; reached=B; stopped=None
    hi=B
    while hi>lo_lim and time.time()-cap_t<900:
        lo=max(hi-4999,lo_lim)
        r,e=rpc("eth_getLogs",[{"fromBlock":hex(lo),"toBlock":hex(hi),"address":pm,"topics":[d["init"]]}],t=60)
        if e: stopped=e; break
        rows+=r; reached=lo; hi=lo-1
    ps=[]
    for l in rows:
        t=l["topics"]; w=[l["data"][2:][j*64:(j+1)*64] for j in range(len(l["data"][2:])//64)]
        hk="0x"+w[d["hooks_word"]][-40:] if len(w)>d["hooks_word"] else None
        ps.append({"pool_id":t[1],"currency0":"0x"+t[2][-40:],"currency1":"0x"+t[3][-40:],"hooks":hk,"block":u(l["blockNumber"])})
    inits[i]=ps
    nat=[p for p in ps if p["currency0"]=="0x"+"0"*40]
    res[i]={"менеджер":pm,"диапазон_блоков":[reached,B],"глубина_блоков":B-reached,"остановка":stopped or ("лимит 2 000 000 блоков" if reached<=lo_lim else "лимит 15 минут"),
            "initialize_всего":len(ps),"с_currency0_0x0":len(nat),"нативных_без_крючка":sum(1 for p in nat if p["hooks"]=="0x"+"0"*40),
            "currency1_нативных_пулов_среди_монет_бота":sum(1 for p in nat if p["currency1"] in botc)}
    print(i,json.dumps(res[i],ensure_ascii=False))
# справочник бота
reg={}
if coins:
    for k in coins:
        for p in k.get("pools") or []:
            fam=str(p.get("family"))
            for i in DEX:
                if fam==i or (fam.startswith(i) and i in fam):
                    r=reg.setdefault(i,{"всего_PoolId":set(),"со_встречной_0x0":set(),"pairs":collections.Counter()})
                    pid=json.dumps(p.get("pool"),sort_keys=True); r["всего_PoolId"].add(pid); r["pairs"][str(p.get("pair"))[:42]]+=1
                    if str(p.get("pair")).lower().startswith("0x"+"0"*40) or str(p.get("pair")).upper() in ("BNB","NATIVE"): r["со_встречной_0x0"].add(pid)
res["справочник_бота"]={i:{"всего_PoolId":len(v["всего_PoolId"]),"со_встречной_0x0":len(v["со_встречной_0x0"]),"топ_pair":v["pairs"].most_common(5)} for i,v in reg.items()}
print("справочник бота:",json.dumps(res["справочник_бота"],ensure_ascii=False))
json.dump(res,open(OUT+"scale.json","w"),ensure_ascii=False,indent=1)
json.dump(inits,open(OUT+"initialize_pools.json","w"),ensure_ascii=False)
# ---------- 34: настоящие транзакции
real={"B":B}
def poolids_native(i):
    ps=[p for p in inits.get(i,[]) if p["currency0"]=="0x"+"0"*40 and p["hooks"]=="0x"+"0"*40]
    src="Initialize в логах"
    if not ps and coins:
        out=[]
        for k in coins:
            for p in k.get("pools") or []:
                if str(p.get("family"))==i and str(p.get("pair")).lower().startswith("0x"+"0"*40):
                    pid=(p.get("pool") or {}); pid=pid.get("Singleton",{}).get("id") or json.dumps(pid)
                    out.append({"pool_id":pid})
        ps=out[:3]; src="справочник бота" if ps else "нет"
    return ps[:3],src
for i,d in DEX.items():
    ps,src=poolids_native(i); ent={"источник_PoolId":src,"нативных_без_крючка_найдено":len(ps),"пулы":[]}
    for p in ps:
        pid=p["pool_id"]; found=[]; hi=B; chunks=0
        while chunks<120 and len(found)<2 and time.time()-cap_t<1500:
            lo=hi-999; r,e=rpc("eth_getLogs",[{"fromBlock":hex(lo),"toBlock":hex(hi),"address":d["vals"]["dex.pool_manager"],"topics":[d["swap"],pid]}],t=60); chunks+=1
            if e: ent["ошибка"]=e; break
            for l in r or []:
                if len(found)>=2: break
                tx,_=rpc("eth_getTransactionByHash",[l["transactionHash"]])
                if tx and str(tx.get("to")).lower()==str(d["vals"]["dex.universal_router"]).lower():
                    found.append({"хеш":l["transactionHash"],"блок":u(tx["blockNumber"]),"длина_input_байт":(len(tx["input"])-2)//2})
            hi=lo-1
        ent["пулы"].append({"PoolId":pid,"транзакции_через_UR":found,"просмотрено_кусков_по_1000":chunks})
    real[i]=ent; print("п.34",i,json.dumps(ent,ensure_ascii=False)[:600])
json.dump(real,open(OUT+"real_tx.json","w"),ensure_ascii=False,indent=1)
print("всего запросов:",N[0],"время,с:",int(time.time()-T0))
