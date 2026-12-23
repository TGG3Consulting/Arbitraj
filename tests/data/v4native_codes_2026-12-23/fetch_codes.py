import json, sys, urllib.request, hashlib
RC=[0x0000000000000001,0x0000000000008082,0x800000000000808A,0x8000000080008000,0x000000000000808B,0x0000000080000001,0x8000000080008081,0x8000000000008009,0x000000000000008A,0x0000000000000088,0x0000000080008009,0x000000008000000A,0x000000008000808B,0x800000000000008B,0x8000000000008089,0x8000000000008003,0x8000000000008002,0x8000000000000080,0x000000000000800A,0x800000008000000A,0x8000000080008081,0x8000000000008080,0x0000000080000001,0x8000000080008008]
ROT=[[0,36,3,41,18],[1,44,10,45,2],[62,6,43,15,61],[28,55,25,21,56],[27,20,39,8,14]]
M=(1<<64)-1
def rol(x,n): n%=64; return ((x<<n)&M)|(x>>(64-n)) if n else x
def f(A):
    for rc in RC:
        C=[A[x][0]^A[x][1]^A[x][2]^A[x][3]^A[x][4] for x in range(5)]
        D=[C[(x-1)%5]^rol(C[(x+1)%5],1) for x in range(5)]
        A=[[A[x][y]^D[x] for y in range(5)] for x in range(5)]
        B=[[0]*5 for _ in range(5)]
        for x in range(5):
            for y in range(5): B[y][(2*x+3*y)%5]=rol(A[x][y],ROT[x][y])
        A=[[B[x][y]^((~B[(x+1)%5][y])&B[(x+2)%5][y]) for y in range(5)] for x in range(5)]
        A[0][0]^=rc
    return A
def keccak256(data):
    rate=136; p=bytearray(data); p.append(0x01)
    while len(p)%rate: p.append(0)
    p[-1]|=0x80
    A=[[0]*5 for _ in range(5)]
    for off in range(0,len(p),rate):
        blk=p[off:off+rate]
        for i in range(rate//8):
            A[i%5][i//5]^=int.from_bytes(blk[i*8:(i+1)*8],"little")
        A=f(A)
    out=b""
    for i in range(4): out+=A[i%5][i//5].to_bytes(8,"little")
    return out

def rpc(url, m, p):
    r=urllib.request.Request(url, data=json.dumps({"jsonrpc":"2.0","id":1,"method":m,"params":p}).encode(), headers={"Content-Type":"application/json","User-Agent":"evm-reader"})
    return json.load(urllib.request.urlopen(r, timeout=60))
net, url, out = sys.argv[1], sys.argv[2], sys.argv[3]
items = [x.split('=') for x in sys.argv[4:]]
bn = rpc(url,"eth_blockNumber",[])["result"]
blk = rpc(url,"eth_getBlockByNumber",[bn,False])["result"]
res = {"сеть": net, "rpc": url.split('/')[2], "блок": int(bn,16), "хеш_блока": blk["hash"], "коды": {}}
for name, addr in items:
    code = rpc(url,"eth_getCode",[addr,bn])["result"]
    b = bytes.fromhex(code[2:])
    proof = rpc(url,"eth_getProof",[addr,[],bn]).get("result",{})
    fn = f"{name}.runtime.hex"
    open(f"{out}/{fn}","w").write(code[2:]+"\n")
    res["коды"][name] = {"адрес": addr, "длина_байт": len(b), "keccak256_кода": "0x"+keccak256(b).hex(), "codeHash_getProof": proof.get("codeHash"), "файл": fn,
        "sha256_файла": hashlib.sha256(open(f"{out}/{fn}","rb").read()).hexdigest()}
json.dump(res, open(f"{out}/codes.json","w"), ensure_ascii=False, indent=1)
print(json.dumps(res, ensure_ascii=False, indent=1))
