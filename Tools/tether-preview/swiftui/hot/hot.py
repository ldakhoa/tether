#!/usr/bin/env python3
"""Prototype: swap edited SwiftUI code into the running preview, without reloading the page.

    hot/hot.py Sources/App --port 4100     # then open http://127.0.0.1:4100/?device=phone

The first build compiles the app with every function replaceable. After that, saving a file compiles
only the declarations that changed into a small WebAssembly module, which the page links into the
running app. README.md says how, and which edits still restart the app.
"""
import argparse, json, re, shutil, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import hashlib
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parent))
sys.dont_write_bytecode=True
import build as b

# Kept free after the app's own memory and function table, here and in client.js.
ROOM_BYTES,ROOM_TABLE=4096*65536,200_000

class Full(Exception):
    """The edit cannot be swapped into the running app."""

def parse(path):
    data=path.read_bytes()
    r=subprocess.run(["swiftc","-frontend","-dump-parse","-dump-ast-format","json",str(path)],capture_output=True)
    if r.returncode: raise SyntaxError(r.stderr.decode())
    return data,json.loads(r.stdout)["items"]

TOKEN=re.compile(rb'[\w$]+|"(?:[^"\\]|\\.)*"|.',re.S)
def span(data,node,attrs=()):
    start=min([node["range"]["start"]]+[a["range"]["start"] for a in attrs if a.get("range")])
    if start and data[start-1:start]==b"@": start-=1
    return start,TOKEN.match(data,node["range"]["end"]).end()
def name(n): return n.get("name",{}).get("base_name",{}).get("name","") if isinstance(n.get("name"),dict) else ""
TYPES={"struct_decl","class_decl","enum_decl","extension_decl","protocol","actor_decl"}

def members(data,node,path):
    """[(kind,key,text,info)]; kinds: body (replaceable), fixed (storage and anything else), type"""
    out=[]; ms=node if isinstance(node,list) else node.get("members",[]); i=0
    while i<len(ms):
        m=ms[i]; k=m["_kind"]
        if k=="pattern_binding_decl":
            vs=[]; j=i+1
            while j<len(ms) and ms[j]["_kind"]=="var_decl" and ms[j]["range"]["start"]<=m["range"]["end"]: vs.append(ms[j]); j+=1
            attrs=[a for v in vs for a in v.get("attrs",[])]
            a,z=span(data,m,attrs); text=data[a:z].decode(); i=j
            acc=[x for v in vs for x in v.get("accessors",[])]
            computed=len(vs)==1 and acc and "=" not in text.split("{")[0]
            out.append(("var" if computed else "fixed",path+"."+",".join(map(name,vs)),text,{"name":name(vs[0]) if vs else "", "at":data[a:].decode().find(name(vs[0])) if vs else 0,"offset":a})); continue
        a,z=span(data,m,m.get("attrs",[])) if m.get("range") else (0,0); text=data[a:z].decode(); i+=1
        if k in("import_decl",): out.append(("import",text,text,{})); continue
        if k=="func_decl":
            ps=[(p.get("api_name") or name(p) or "_") if isinstance(p.get("api_name",""),str) else p["api_name"].get("name","_") for p in m.get("params",{}).get("params",[])]
            head=text.split("{")[0]
            out.append(("func",path+"."+re.sub(r"\s+"," ",head).strip(),text,{"name":name(m),"offset":a})); continue
        if k in TYPES:
            n=name(m); head=text.split("{")[0]
            if k=="extension_decl": n=re.search(r"extension\s+([\w.]+)",head)[1]
            p=(path+"."+n) if path and k!="extension_decl" else n
            key=("ext " if k=="extension_decl" else "")+p+("" if k!="extension_decl" else "|"+re.sub(r"\s+"," ",head).strip())
            out.append(("type",key,text,{"name":n,"path":p,"head":re.sub(r"\s+"," ",head).strip(),"members":members(data,m,p),"main":any(x["_kind"]=="main_type_attr" for x in m.get("attrs",[])),"ext":k=="extension_decl","kind":k})); continue
        if k=="var_decl" and not m.get("range"): continue
        out.append(("fixed",path+"."+k+re.sub(r"\s+"," ",text.split("{")[0]),text,{"name":name(m)}))
    return out

def flat(ms,owner=None):
    for m in ms:
        yield m,owner
        if m[0]=="type": yield from flat(m[3]["members"],m)
norm=lambda t: re.sub(r"\s+"," ",re.sub(r"//.*","",t)).strip()

def labels(text):
    """f(a b: Int, _ c: X) -> f(a:_:)"""
    at=text.index("("); d=0; parts=[]; cur=""
    for c in text[at:]:
        if c in "([{<": d+=1
        if c in ")]}>" : 
            d-=1
            if d==0: break
        if c=="," and d==1: parts.append(cur); cur=""
        elif not(c=="(" and d==1): cur+=c
    if cur.strip(): parts.append(cur)
    return "("+"".join(re.sub(r"^(@\w+\s+)*","",p.strip()).split(":")[0].split()[0]+":" for p in parts)+")"

def plan(old,new,touched=frozenset()):
    """What the side module must hold, by comparing the base build's source with the source now."""
    files={}
    O={f:parsed for f,parsed in old.items()}
    renewed=set()   # types whose storage changed: a new type of the same name takes their place
    while True:
        again=False; files={}; keys=set()
        hit=lambda t: any(re.search(r"\b"+r+r"\b",t) for r in renewed)
        for f,items in new.items():
            base={m[1]:(m,o) for m,o in flat(O.get(f,[]))}; out=[]
            seen=set()
            def visit(ms,owner):
                nonlocal again
                for m in ms:
                    kind,key,text,info=m; seen.add(key); was=base.get(key)
                    if kind=="import": continue
                    if owner and owner[3]["name"] in renewed: continue
                    if kind=="type":
                        if was is None: out.append((None if not owner else owner[3]["path"],text,None)); continue
                        if info["name"] in renewed and not info["ext"]:
                            if owner: raise Full(f"the stored properties of nested type {key} changed")
                            out.append((None,text,None)); continue
                        if was[0][3]["head"]!=info["head"]:
                            if info["main"] or info["ext"]: raise Full(f"the declaration of {key} changed")
                            renewed.add(info["name"]); again=True; continue
                        visit(info["members"],m); continue
                    path=owner[3]["path"] if owner else None
                    changed=was is None or norm(was[0][2])!=norm(text) or (renewed and hit(text)) or (f,key) in touched
                    if not changed: continue
                    if kind in("var","func"):
                        if owner and owner[3]["main"]: raise Full(f"{key} changed")
                        if was is None: 
                            out.append((path,text,None)); continue
                        keys.add((f,key)); out.append((path,text,info["name"]+(labels(text[text.index(info["name"]):]) if kind=="func" else ""))); continue
                    if owner is None or owner[3]["main"] or owner[3]["ext"]: raise Full(f"{key or 'a global'} changed")
                    renewed.add(owner[3]["name"]); again=True
            visit(items,None)
            for k,(m,o) in base.items():
                if k not in seen and m[0]=="fixed" and o and o[3]["name"] not in renewed and not o[3]["main"]:
                    if any(x[1]==o[1] for x,_ in flat(items)): renewed.add(o[3]["name"]); again=True
            if out: files[f]=out
            if again: break
        if not again: return files,renewed,keys
STRIP=re.compile(r"\b(private|fileprivate|public|internal|open|override|final)(\(set\))?\s+")
def render(files,new,n):
    result={}
    for f,out in files.items():
        lines=[f'@_private(sourceFile: "{f.name}") import PreviewApp']+[m[2] for m in new[f] if m[0]=="import"]
        for path,text,target in out:
            if target:
                base=target.split("(")[0]; head,rest=text.split("{",1)
                head=re.sub(r"\b(var|func)\s+"+re.escape(base)+r"\b",lambda m:f"{m[1]} __hot{n}_{base}",STRIP.sub("",head),count=1)
                text=f"@_dynamicReplacement(for: {target}) {head}{{{rest}"
            lines.append(f"extension {path} {{\n{text}\n}}" if path else text)
        result[f]="\n".join(lines)+"\n"
    return result

class Hot:
    def __init__(self,source,proj,out):
        self.source,self.proj,self.out=source,proj,out
        W=self.proj/".build/wasm/out"; self.products=W/"Products/Debug-webassembly-wasm32"
        sdk=next(Path.home().glob(f".swiftpm/swift-sdks/*/{b.SDK}/wasm32-unknown-wasip1")); lib=sdk/"swift.xctoolchain/usr/lib/swift_static"
        maps=[p for p in (self.proj/".build/wasm/checkouts").glob("*/Sources/*/include/module.modulemap")]+[p for p in (b.cache_folder()/"hot/runtime").rglob("include/module.modulemap") if ".build" not in p.parts]
        maps+=sorted((W/"Intermediates.noindex/GeneratedModuleMaps-webassembly-wasm32").glob("WebObjCBlocks.modulemap"))
        self.cc=["-target","wasm32-unknown-wasip1","-sdk",str(sdk/"WASI.sdk"),"-resource-dir",str(lib),"-I",str(self.products),"-I",str(W/"Intermediates.noindex/PreviewApp.build/Debug-webassembly-wasm32/PreviewApp-p.build/Objects-normal/wasm32/Modules"),"-swift-version","5","-Onone","-module-cache-path",str(self.out/"mc")]
        self.cc+=["-load-plugin-executable",str(W/"Products/Debug-linux-x86_64/SwiftUIWebMacros")+"#SwiftUIWebMacros"]
        for m in maps: self.cc+=["-Xcc",f"-fmodule-map-file={m}"]
        self.rt=lib/"wasi/wasm32/swiftrt.o"
        self.base={f:members(*parse(p),"") for f,p in b.swift_sources(self.proj/"Sources/PreviewApp").items()}
        d=(self.out/"app.wasm").read_bytes(); self.mem,self.table=limits(d); self.end=(self.mem+ROOM_BYTES,self.table+ROOM_TABLE); self.n=0
        self.touched=set()   # swapped before: back to the first version is a change too
    def patch(self):
        t=[time.time()]; self.n+=1; n=self.n; w=self.out/f"p{n}"; shutil.rmtree(w,ignore_errors=True); w.mkdir()
        new={f:members(*parse(p),"") for f,p in b.swift_sources(self.source).items()}
        files,renewed,keys=plan(self.base,new,self.touched); t.append(time.time())
        if not files: return None
        srcs=[]
        for f,text in render(files,new,n).items():
            p=w/("hot_"+str(f).replace("/","_")); p.write_text(text); srcs.append(str(p))
        r=subprocess.run(["swiftc","-frontend","-c","-parse-as-library","-module-name",f"Hot{n}",*self.cc,"-disable-previous-implementation-calls-in-dynamic-replacements",*srcs,"-o",str(w/"hot.o")],capture_output=True,text=True)
        if r.returncode: raise SyntaxError(r.stderr)
        t.append(time.time())
        link(w/"hot.o",self.rt,self.mem,self.table,w/"hot.wasm"); 
        d=(w/"hot.wasm").read_bytes(); t.append(time.time())
        mem,table=ends(d)
        if mem>self.end[0] or table>self.end[1]: raise Full("the room for new code is used up")
        self.mem,self.table=mem,table; self.touched|=keys
        return {"n":n,"file":str(w/"hot.wasm"),"bytes":len(d),"renewed":sorted(renewed),"parse":round(t[1]-t[0],2),"compile":round(t[2]-t[1],2),"link":round(t[3]-t[2],2)}

def limits(d):
    p=8
    def u():
        nonlocal p; r=s=0
        while True:
            x=d[p]; p+=1; r|=(x&127)<<s; s+=7
            if x<128: return r
    mem=table=0
    while p<len(d):
        i=d[p]; p+=1; n=u(); e=p+n
        if i==4: u(); p+=1; u(); table=u()
        if i==5: u(); u(); mem=u()*65536
        p=e
    return mem,table
def ends(d):
    """Where the next side module can start: the memory and table this one asks to import."""
    p=8; mem=table=0
    def u():
        nonlocal p; r=s=0
        while True:
            x=d[p]; p+=1; r|=(x&127)<<s; s+=7
            if x<128: return r
    while p<len(d):
        i=d[p]; p+=1; n=u(); e=p+n
        if i==2:
            for _ in range(u()):
                l=u(); p+=l; l=u(); p+=l; k=d[p]; p+=1
                if k==0: u()
                elif k==3: p+=2
                else:
                    if k==1: p+=1
                    f=u(); v=u()
                    if f&1: u()
                    if k==2: mem=v*65536
                    else: table=v
        p=e
    return mem,table
def link(obj,rt,mem,table,out):
    subprocess.run(["wasm-ld","--no-entry","--experimental-pic","--import-memory","--import-table","--unresolved-symbols=import-dynamic",f"--global-base={mem}",f"--table-base={table}","-z","stack-size=1048576","--export=__wasm_call_ctors","--export=__wasm_apply_data_relocs","--export=__heap_base",str(obj),str(rt),"-o",str(out)],check=True)


def runtime():
    """A copy of the pinned runtime in which a view's body can change its type while it runs."""
    pinned=b.fetch_runtime(b.cache_folder()); copy=b.cache_folder()/"hot/runtime"
    if not copy.exists(): copy.parent.mkdir(parents=True,exist_ok=True); b.run("git","clone","--quiet",str(pinned),str(copy))
    view=copy/"Sources/SwiftUIWebCore/API/View.swift"; text=view.read_text()
    if "@_typeEraser" not in text: view.write_text(text.replace("@MainActor @preconcurrency\npublic protocol View","@_typeEraser(AnyView)\n@MainActor @preconcurrency\npublic protocol View",1))
    b.sync({Path("HotReload.swift"):HERE/"HotReload.swift"},copy/"Sources/SwiftUIWebCore/Hot")
    return copy

def base(source,proj,out):
    """The whole app, with replaceable functions and every symbol exported for later modules."""
    rt=runtime(); b.check_entry(b.swift_sources(source)); b.check_tools()
    b.sync(b.swift_sources(source),proj/"Sources/PreviewApp")
    text=b.manifest(rt,b.needed_traits(rt,source))
    text=text.replace("[.swiftLanguageMode(.v5)]",'[.swiftLanguageMode(.v5), .unsafeFlags(["-Xfrontend","-enable-implicit-dynamic","-Xfrontend","-enable-private-imports"])]')
    link="".join(f', "-Xlinker", "{flag}"' for flag in ("--export-all","--export-table","--growable-table","--export=__stack_pointer"))
    text=text.replace('"stack-size=4194304"','"stack-size=4194304"'+link)
    if not (proj/"Package.swift").is_file() or (proj/"Package.swift").read_text()!=text: (proj/"Package.swift").write_text(text)
    package=b.compile_app(rt,proj,True); out.mkdir(parents=True,exist_ok=True)
    (out/"app.wasm").write_bytes(b.strip((package/"PreviewApp.wasm").read_bytes()))
    with tempfile.TemporaryDirectory() as work: assets=b.read_assets(rt,source,Path(work))
    host=(b.HERE/"host.js").read_text(); start,end=host.index("  const packed"),host.index("  await init(")
    host=f"import {json.dumps(str(HERE/'client.js'))};\n"+host[:start]+"  const module = await WebAssembly.compileStreaming(request('app.wasm'));\n"+host[end:]
    entry=out/"host.js"; entry.write_text(host.replace("'./","'"+str(b.HERE)+"/"))
    script=b.run(str(b.HERE/"node_modules/.bin/esbuild"),str(entry),"--bundle","--format=esm","--log-level=error",f"--alias:swiftui-app={package/'index.js'}",f"--alias:@bjorn3/browser_wasi_shim={b.HERE/'node_modules/@bjorn3/browser_wasi_shim'}",capture=True)
    (out/"index.html").write_bytes(b.page(source.stem,script,b"",assets,b.licenses(rt,proj)))

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        path=self.path.partition("?")[0]; server=self.server
        if path=="/changes":
            self.send_response(200); self.send_header("Content-Type","text/event-stream"); self.send_header("Cache-Control","no-store"); self.end_headers()
            seen=len(server.events)
            try:
                # A page that was just opened runs the base build, so it needs the latest module.
                if server.latest: self.wfile.write(f"data: {json.dumps(server.latest)}\n\n".encode())
                while True:
                    with server.changed: server.changed.wait_for(lambda:len(server.events)>seen,10)
                    for event in server.events[seen:]: self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
                    seen=len(server.events); self.wfile.write(b":\n\n"); self.wfile.flush()
            except OSError: return
        name=path.lstrip("/") or "index.html"
        if not re.fullmatch(r"index\.html|app\.wasm|p\d+/hot\.wasm",name) or not (server.out/name).is_file(): self.send_error(404); return
        data=(server.out/name).read_bytes(); self.send_response(200)
        self.send_header("Content-Type","application/wasm" if name.endswith("wasm") else "text/html; charset=utf-8")
        self.send_header("Content-Length",str(len(data))); self.send_header("Cache-Control","no-store"); self.end_headers(); self.wfile.write(data)
    def log_message(self,*_): pass

def main():
    parser=argparse.ArgumentParser(description=__doc__,formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("source",type=Path); parser.add_argument("--port",type=int,default=4100); args=parser.parse_args()
    source=args.source.resolve(strict=True); key=hashlib.sha256(str(source).encode()).hexdigest()[:16]
    proj,out=(b.cache_folder()/"hot"/kind/key for kind in("apps","out"))
    base(source,proj,out); hot=Hot(source,proj,out)
    server=ThreadingHTTPServer(("127.0.0.1",args.port),Handler); server.daemon_threads=True
    server.out,server.events,server.latest,server.changed=out,[],None,threading.Condition()
    threading.Thread(target=server.serve_forever,daemon=True).start()
    print(f"http://127.0.0.1:{args.port}/?device=phone",flush=True)
    def tell(event):
        with server.changed: server.events.append(event); server.changed.notify_all()
    stamp=lambda:{str(p):p.stat().st_mtime_ns for p in b.swift_sources(source).values()}
    last=stamp()
    while True:
        time.sleep(0.1)
        try: now=stamp()
        except (OSError,ValueError): continue
        if now==last: continue
        last=now; started=time.time()
        try:
            r=hot.patch()
            if r is None: continue
            server.latest={"url":f"p{r['n']}/hot.wasm"}; tell(server.latest); print(f"swapped in {time.time()-started:.2f} s, {r['bytes']:,} bytes",flush=True)
        except SyntaxError as error: tell({"error":str(error)[:2000]}); print(error,flush=True)
        except Full as reason:
            print(f"restarting the app: {reason}",flush=True)
            try: base(source,proj,out); hot=Hot(source,proj,out); server.latest=None; tell({"reload":True}); print(f"restarted in {time.time()-started:.1f} s",flush=True)
            except subprocess.CalledProcessError: tell({"error":"The build failed."})

if __name__=="__main__": main()
