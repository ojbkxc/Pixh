"""Fixed synthetic local provider and independent durable readback.

The runner adapter must prove isolation before opening the listener. No
credentials, arbitrary URL, real provider or externally listening socket.
"""
from contextlib import contextmanager, closing
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
from threading import Event, Lock, Thread
import time

from reset_candidate_policy import require

HOST="127.0.0.1"; PORT=4446; PATH="/v1/chat/completions"
ENDPOINT=f"http://{HOST}:{PORT}{PATH}"
MODEL="fixture-model"; MEMBER="Fixture Agent"; ROLE="Fixture analyst"
TITLES=("Fixture first task","Fixture unknown task")
DESCRIPTIONS=("Return the synthetic acceptance result.","Return no completed result.")
REPLY="fixture synthetic team response"


def encoded(obj):
    return json.dumps(obj,sort_keys=True,separators=(",",":"),ensure_ascii=False).encode("utf-8")


def context_text(index):
    return encoded({"taskTitle":TITLES[index],"taskDescription":DESCRIPTIONS[index],
                    "memberRole":ROLE,"dependencies":[]}).decode("utf-8")


def request_bytes(index):
    return encoded({"model":MODEL,"stream":True,"n":1,
                    "messages":[{"role":"user","content":context_text(index)}]})


def digest(raw):
    return hashlib.sha256(raw).digest()


class Fixture:
    def __init__(self):
        self.lock=Lock(); self.allowed=None; self.posts=[]; self.refused=0
        self.stop=Event(); self.pending=Event(); self.closed=Event()

    def authorize_once(self,index):
        with self.lock:
            require(self.allowed is None and self.refused==0 and len(self.posts)==index
                    and index in (0,1),"team-fixture-consent-order")
            self.allowed=index

    def admit(self,method,path,headers,raw):
        with self.lock:
            try:
                index=self.allowed
                require(index in (0,1) and len(self.posts)==index and self.refused==0
                        and method=="POST" and path==PATH
                        and headers.get_all("Host")==[f"{HOST}:{PORT}"]
                        and len(headers.get_all("Content-Length") or ())==1
                        and headers.get_all("Transfer-Encoding") is None
                        and all(headers.get_all(k) is None for k in ("Authorization","Proxy-Authorization","Cookie"))
                        and headers.get("Content-Type")=="application/json"
                        and headers.get("Content-Length")==str(len(raw))
                        and raw==request_bytes(index),"team-fixture-request-refused")
                self.posts.append(digest(raw));self.allowed=None
                return index
            except Exception:
                self.refused+=1
                raise

    def counts(self):
        with self.lock:return len(self.posts),self.refused

    def reject(self):
        with self.lock:self.refused+=1


def event(content=None,finish=None):
    row={"id":"fixture","object":"chat.completion.chunk","choices":[
         {"index":0,"delta":{} if content is None else {"content":content},"finish_reason":finish}]}
    return b"data: "+encoded(row)+b"\n\n"


@contextmanager
def serve(verify_isolation):
    # Actual adapter rechecks network namespace/caps/process scope here.
    verify_isolation()
    fixture=Fixture()
    class Handler(BaseHTTPRequestHandler):
        def log_message(self,*_):pass
        def send_error(self,code,*args,**kwargs):
            fixture.reject(); super().send_error(code,*args,**kwargs)
        def do_POST(self):
            try:
                raw_length=self.headers.get("Content-Length","")
                require(raw_length.isdecimal() and 0<int(raw_length)<=65536,"team-fixture-length")
                self.connection.settimeout(2)
                raw=self.rfile.read(int(raw_length))
                index=fixture.admit(self.command,self.path,self.headers,raw)
            except (ValueError,OSError):
                self.send_error(400);return
            self.send_response(200)
            self.send_header("Content-Type","text/event-stream")
            self.send_header("Connection","close")
            self.end_headers()
            try:
                if index==0:
                    for row in (event(REPLY),event(finish="stop"),b"data: [DONE]\n\n"):
                        self.wfile.write(row);self.wfile.flush()
                else:
                    fixture.pending.set()
                    deadline=time.monotonic()+12
                    # No terminal; cancellation or bounded EOF leaves remote
                    # outcome unknown. No synthetic assistant completion.
                    while not fixture.stop.wait(.2) and time.monotonic()<deadline:
                        self.wfile.write(b": fixture pending\n\n");self.wfile.flush()
            except (BrokenPipeError,ConnectionResetError,TimeoutError):pass
            finally:
                if index==1:fixture.closed.set()
                self.close_connection=True
    class Server(ThreadingHTTPServer):
        daemon_threads=False
        block_on_close=True
        allow_reuse_address=False
    server=Server((HOST,PORT),Handler)
    thread=Thread(target=server.serve_forever,daemon=False);thread.start()
    try:yield fixture
    finally:
        fixture.stop.set();server.shutdown();server.server_close();thread.join(timeout=5)
        require(not thread.is_alive(),"team-fixture-server-cleanup")


def n(raw,i):
    return int.from_bytes(raw[1+i*8:1+(i+1)*8],"little")


def le(value):
    return value.to_bytes(8,"little")


def selection_digest(profile,revision,model,context_hash):
    return digest(b"PIXH-model-selection-v1\0"+le(profile)+le(revision)+le(len(model))+
                  model.encode()+context_hash)


def verify_records(rows,bodies,task_ids,member_id,post_hashes):
    """Independently bind the two actual wire bytes to immutable durable
    queue/arm/settlement records. Denial must not create an extra run/queue.
    Expected successful task is reviewed accepted; second is remote unknown.
    """
    require(len(task_ids)==2 and task_ids[0]!=task_ids[1] and all(type(x) is int and x>0 for x in task_ids)
            and type(member_id) is int and member_id>0
            and post_hashes==[digest(request_bytes(i)) for i in (0,1)],"team-fixture-wire-digest")
    records=[(seq,rid,raw) for seq,rid,raw in rows if raw and raw[0] in (10,11,12,13,14,15,16)]
    # This acceptance exercises an explicit cancellation, not a passive
    # unknown settlement from EOF. Require the committed fenced cancel
    # record before the remote-unknown terminal record.
    require([raw[0] for _,_,raw in records] == [10,12,13,15,10,12,16,14],
            "team-fixture-record-sequence")
    results={};scope_profile=None
    for i,task in enumerate(task_ids):
        group=records[:4] if i==0 else records[4:]
        q=group[0][2]; arm=group[1][2]
        require(len(q)==177+len(MODEL) and q[177:]==MODEL.encode() and n(q,5)==task
                and n(q,9)==member_id and n(q,13)==len(MODEL)
                and all(n(q,k)>0 for k in (0,1,2,6,7,8,9,10,11,12))
                and q[145:177]==post_hashes[i] and len(arm)==113,"team-fixture-queue")
        text=context_text(i).encode()
        context=digest(b"PIXH-team-request-context-v1\0"+b"".join(le(n(q,k)) for k in
                       (0,1,5,6,7,8,9,10))+le(len(text))+text)
        require(q[113:145]==context,"team-fixture-context-binding")
        selection=selection_digest(n(q,11),n(q,12),MODEL,context)
        key=tuple(n(q,k) for k in (0,1,2))
        identity=(key[:2],n(q,11),n(q,12))
        require(scope_profile is None or scope_profile==identity,"team-fixture-profile-scope")
        scope_profile=identity
        require(tuple(n(arm,k) for k in (0,1,2))==key and n(arm,3)==task
                and n(arm,4)==n(q,3)+1 and n(arm,5)==n(q,4)+1
                and arm[49:81]==selection and arm[81:113]==post_hashes[i],"team-fixture-arm")
        for _,_,raw in group[2:]:
            require(len(raw)>=105 and tuple(n(raw,k) for k in (0,1,2))==key and n(raw,3)==task
                    and n(raw,4)==n(arm,5)+1 and raw[41:73]==selection and raw[73:105]==post_hashes[i],
                    "team-fixture-settlement-binding")
        require(len({n(raw,4) for _,_,raw in group[2:]})==1,"team-fixture-fence")
        if i==0:
            _,rid,done=group[2];review=group[3][2]
            body=REPLY.encode()
            require(len(done)==145 and int.from_bytes(done[105:113],"little")==len(body)
                    and done[113:145]==digest(body) and bodies.get(rid)==body
                    and len(review)==114 and review[113]==1
                    and int.from_bytes(review[105:113],"little")>0,"team-fixture-complete-review")
            results[task]=(key[2],int.from_bytes(review[105:113],"little"),rid)
        else:
            end=group[-1][2]
            require(len(end)==106 and end[105]==2
                    and len(group)==4 and group[2][2][0]==16 and len(group[2][2])==105,
                    "team-fixture-remote-unknown")
            results[task]=(key[2],None,None)
    require(results[task_ids[0]][0]!=results[task_ids[1]][0]
            and set(bodies)=={results[task_ids[0]][2]},"team-fixture-no-fabricated-body")
    return results


def readback(root,task_ids,member_id,post_hashes):
    profile=Path(root)/"profile-v1"
    catalog=profile/"catalog-v2.sqlite3"
    provider=profile/"provider-profiles-v1.sqlite3"
    for database in (catalog,provider):
        require(database.is_file() and not database.is_symlink()
                and database.resolve(strict=True)==database,"team-fixture-db-ownership")
        for ext in ("-wal","-shm","-journal"):
            sidecar=database.parent/(database.name+ext)
            require(not sidecar.exists() and not sidecar.is_symlink(),"team-fixture-db-sidecar")
    with closing(sqlite3.connect(catalog.as_uri()+"?mode=ro",uri=True)) as conn:
        require(conn.execute("PRAGMA quick_check").fetchall()==[("ok",)]
                and conn.execute("PRAGMA application_id").fetchone()==(0x50495848,)
                and conn.execute("PRAGMA user_version").fetchone()==(5,),"team-fixture-catalog")
        rows=conn.execute("SELECT seq,request_id,payload FROM request_journal ORDER BY seq LIMIT 128").fetchall()
        raw_bodies=conn.execute("SELECT request_id,body FROM transcript_body ORDER BY request_id LIMIT 16").fetchall()
        require(0<len(rows)<128 and len(raw_bodies)==1,"team-fixture-db-bounds")
        result=verify_records(rows,dict(raw_bodies),task_ids,member_id,post_hashes)
        queue_profiles={(n(raw,11),n(raw,12)) for _,_,raw in rows if raw[0]==10}
    with closing(sqlite3.connect(provider.as_uri()+"?mode=ro",uri=True)) as conn:
        require(conn.execute("PRAGMA quick_check").fetchall()==[("ok",)],"team-fixture-provider-db")
        rows=conn.execute("SELECT id,revision,state,mode,destination,model FROM provider_profiles LIMIT 2").fetchall()
        require(len(rows)==1 and rows[0][0]>0 and rows[0][1]>0
                and rows[0][2:]==(1,1,ENDPOINT,MODEL)
                and queue_profiles=={rows[0][:2]},"team-fixture-local-profile")
    return result
