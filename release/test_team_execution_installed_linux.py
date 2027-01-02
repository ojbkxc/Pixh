"""Offline contracts only: no OS dialogs or actual installed binary executed."""
from email.message import Message
import http.client
from pathlib import Path
import unittest
from unittest.mock import patch,Mock
import os
import private_candidate as candidate
import private_system_install as install
import team_execution_linux_launch as launcher
import test_team_execution_acceptance as acceptance_tests
from team_execution_loopback_fixture import *
import team_execution_linux_ui as ui
import team_execution_installed_linux as driver


def headers(raw):
    h=Message();h["Host"]=f"{HOST}:{PORT}";h["Content-Length"]=str(len(raw));h["Content-Type"]="application/json"
    return h


def record_fixture():
    member=5;tasks=(6,8);profile=1;rev=3;rows=[];bodies={}
    for i,task in enumerate(tasks):
        key=(1,1,i+1);fields=(*key,20+i,2+i*4,task,task,task+1,task,member,member,profile,rev,len(MODEL))
        text=context_text(i).encode()
        ctx=digest(b"PIXH-team-request-context-v1\0"+b"".join(le(fields[k]) for k in
                   (0,1,5,6,7,8,9,10))+le(len(text))+text)
        req=digest(request_bytes(i));sel=selection_digest(profile,rev,MODEL,ctx)
        queue=b"\x0a"+b"".join(map(le,fields))+ctx+req+MODEL.encode()
        arm=b"\x0c"+b"".join(map(le,(*key,task,21+i,3+i*4)))+sel+req
        target=b"".join(map(le,(*key,task,4+i*4)))+sel+req
        records=[queue,arm]
        if i==0:
            body=REPLY.encode()
            records += [b"\x0d"+target+le(len(body))+digest(body),b"\x0f"+target+le(4)+b"\x01"]
        else:records += [b"\x10"+target,b"\x0e"+target+b"\x02"]
        for raw in records:
            rid=str(len(rows)+1);rows.append((len(rows)+1,rid,raw))
            if raw[0]==13:bodies[rid]=REPLY.encode()
    return rows,bodies,tasks,member,[digest(request_bytes(i)) for i in (0,1)]


class Tests(unittest.TestCase):
    def test_denial_wrong_body_auth_and_replay_refuse(self):
        raw=request_bytes(0)
        f=Fixture()
        with self.assertRaises(ValueError):f.admit("POST",PATH,headers(raw),raw)
        self.assertEqual(f.counts(),(0,1))
        f=Fixture();f.authorize_once(0)
        self.assertEqual(f.admit("POST",PATH,headers(raw),raw),0)
        self.assertEqual(f.counts(),(1,0))
        with self.assertRaises(ValueError):f.admit("POST",PATH,headers(raw),raw)
        self.assertEqual(f.counts(),(1,1))
        for kind in ("auth","body","host","proxy","transfer"):
            f=Fixture();f.authorize_once(0);h=headers(raw);body=raw
            if kind=="auth":h["Authorization"]="synthetic"
            elif kind=="body":body=raw+b" "
            elif kind=="host":h.replace_header("Host","example.test")
            elif kind=="proxy":h["Proxy-Authorization"]="synthetic"
            else:h["Transfer-Encoding"]="chunked"
            with self.subTest(kind=kind),self.assertRaises(ValueError):f.admit("POST",PATH,h,body)
            self.assertEqual(f.counts(),(0,1))

    def test_exact_durable_result_and_review_plus_unknown_no_body(self):
        rows,bodies,tasks,member,posts=record_fixture()
        result=verify_records(rows,bodies,tasks,member,posts)
        self.assertEqual(result[tasks[0]],(1,4,"3"))
        self.assertEqual(result[tasks[1]],(2,None,None))
        for index,offset in ((0,145),(1,81),(2,41),(3,113),(6,41),(7,105)):
            rows,bodies,tasks,member,posts=record_fixture()
            seq,rid,raw=rows[index];changed=bytearray(raw);changed[offset]^=1
            rows[index]=(seq,rid,bytes(changed))
            with self.subTest(index=index),self.assertRaises(ValueError):
                verify_records(rows,bodies,tasks,member,posts)
        rows,bodies,tasks,member,posts=record_fixture();bodies["8"]=b"fake"
        with self.assertRaises(ValueError):verify_records(rows,bodies,tasks,member,posts)

    def test_unknown_settlement_without_exact_committed_cancel_is_not_acceptance(self):
        rows,bodies,tasks,member,posts=record_fixture()
        # Queue + arm + remote-unknown alone may be valid after natural EOF,
        # but is not evidence of the actual user cancellation exercised here.
        missing=[row for row in rows if row[2][0]!=16]
        with self.assertRaisesRegex(ValueError,"team-fixture-record-sequence"):
            verify_records(missing,bodies,tasks,member,posts)
        # Even a valid-looking cancel after closure cannot satisfy acceptance.
        late=[*rows[:6],rows[7],rows[6]]
        with self.assertRaisesRegex(ValueError,"team-fixture-record-sequence"):
            verify_records(late,bodies,tasks,member,posts)
        seq,rid,raw=rows[6]
        oversize=rows.copy();oversize[6]=(seq,rid,raw+b"\x00")
        with self.assertRaisesRegex(ValueError,"team-fixture-remote-unknown"):
            verify_records(oversize,bodies,tasks,member,posts)

    def test_no_generic_webdriver_script_or_navigation(self):
        native=Path("/usr/bin/pixh")
        self.assertTrue(ui.permitted_command("POST","/session",ui.session_payload(native),native,None,None))
        self.assertEqual(ui.session_payload(native)["capabilities"]["alwaysMatch"]["tauri:options"]["args"],[])
        for path in ("execute/sync","url","cookie","actions","window/new"):
            self.assertFalse(ui.permitted_command("POST","/session/s/"+path,{},native,"s",None))
        for selector in ("body","#team-action-send-0","#team-action-send-1, body","#x"):
            self.assertFalse(ui.selector_allowed(selector))
        self.assertTrue(ui.selector_allowed("#team-action-send-7"))
        self.assertTrue(ui.selector_allowed('#provider-transport option[value="local-loopback-anonymous"]'))
        self.assertFalse(ui.permitted_command("POST","/session/s/element/x/value",{"text":"arbitrary"},
                         native,"s",("keys","x","arbitrary")))

    def test_click_diagnostic_fixed_selector_and_last_state_no_raw_dom(self):
        def timed_out(probe,code):
            self.assertIsNone(probe())
            raise ValueError(code)
        cases=((ui.TEAM,None,{},"nav-team-absent"),
               ("#team-setup-refresh","item",{"displayed":False},"team-setup-refresh-hidden"),
               ("#team-setup-enable","item",{"displayed":True,"enabled":False},"team-setup-enable-disabled"),
               ("#team-action-send-91234567890","item",{"displayed":"private raw text"},"team-action-send-invalid-display"),
               ("#team-action-cancel-91234567890","item",{"displayed":True,"enabled":"private raw text"},"team-action-cancel-invalid-enabled"))
        for selector,item,properties,suffix in cases:
            client=ui.WebDriver(Path("/usr/bin/pixh"));recheck=Mock()
            with self.subTest(selector=selector),patch.object(client,"element",return_value=item), \
                 patch.object(client,"property",side_effect=lambda item,name:properties[name]), \
                 patch.object(client,"act") as action,patch.object(ui,"wait_for",side_effect=timed_out):
                with self.assertRaisesRegex(ValueError,"^webdriver-click-visible-"+suffix+"$"):
                    client.click(selector,recheck)
                recheck.assert_not_called();action.assert_not_called()
        for selector in ("body","#team-action-send-1, body","#team-action-send-0"):
            client=ui.WebDriver(Path("/usr/bin/pixh"))
            with patch.object(client,"element") as read:
                with self.assertRaisesRegex(ValueError,"webdriver-control-not-allowed"):
                    client.click(selector,Mock())
                read.assert_not_called()

    def test_click_positive_retains_exact_label_and_pre_action_recheck(self):
        client=ui.WebDriver(Path("/usr/bin/pixh"));recheck=Mock()
        order=[]
        expected=ui.labels("#team-setup-refresh")[0]
        def observed(item,name):
            self.assertEqual(item,"item")
            return {"displayed":True,"enabled":True,"text":expected}[name]
        with patch.object(client,"element",return_value="item"),patch.object(client,"property",side_effect=observed), \
             patch.object(client,"act",side_effect=lambda *args:order.append(args)):
            recheck.side_effect=lambda:order.append("recheck")
            client.click("#team-setup-refresh",recheck)
            self.assertEqual(order,["recheck",("click","item")])

    def test_webdriver_wire_errors_keep_only_fixed_operation_phase_type(self):
        client=ui.WebDriver(Path("/usr/bin/pixh"));client.session="private-session"
        path="/session/private-session/element/private-element/text"
        for exc,kind in ((http.client.RemoteDisconnected("private-body"),"remote-disconnect"),
                        (http.client.BadStatusLine("private-line"),"bad-status-line"),
                        (http.client.LineTooLong("private-line"),"line-too-long"),
                        (TimeoutError("private-address"),"timeout"),
                        (ConnectionResetError("private-address"),"connection-reset")):
            conn=Mock();conn.getresponse.side_effect=exc
            with self.subTest(kind=kind),patch.object(ui.http.client,"HTTPConnection",return_value=conn):
                with self.assertRaisesRegex(ui.WebDriverTransportError,"^webdriver-http-text-headers-"+kind+"$"):
                    client.request("GET",path)
                conn.request.assert_called_once();conn.close.assert_called_once()
        conn=Mock();response=conn.getresponse.return_value;response.status=200
        response.read.side_effect=http.client.IncompleteRead(b"private-data",123)
        with patch.object(ui.http.client,"HTTPConnection",return_value=conn):
            with self.assertRaisesRegex(ValueError,"^webdriver-http-text-body-incomplete-read$"):
                client.request("GET",path)
        response.read.side_effect=None;response.read.return_value=b"private response";response.status=503
        with patch.object(ui.http.client,"HTTPConnection",return_value=conn):
            with self.assertRaisesRegex(ValueError,"^webdriver-http-text-status-503$"):
                client.request("GET",path)

    def test_remote_disconnected_readback_only_once_after_exact_modal_disposition(self):
        client=ui.WebDriver(Path("/usr/bin/pixh"));client.session="session"
        recheck=Mock();modal=(driver.TEAM_TITLE,"Enable local team catalog")
        error=ui.WebDriverTransportError("elements","headers","remote-disconnect")
        with patch.object(client,"element",side_effect=[error,"item"]) as element, \
             patch.object(client,"property",side_effect=[True,"expected"]) as prop, \
             patch.object(client,"window",return_value="window") as window, \
             patch.object(client,"act") as action,patch.object(client,"start") as start:
            driver.wait_ui_readback(client,"#team-setup-status",("expected",),"team-enabled",recheck,"window",modal)
            self.assertEqual(element.call_count,2);self.assertEqual(prop.call_count,2)
            self.assertEqual(recheck.call_count,2);window.assert_called_once()
            action.assert_not_called();start.assert_not_called()
            self.assertIsNone(client._readback_deadline)

    def test_readback_refuses_lost_identity_second_disconnect_and_other_errors(self):
        modal=(driver.TEAM_TITLE,"Enable local team catalog")
        for stage,selector,disp,error,ownership,handle,expected in (
            ("task-assigned","#catalog-board",None,ui.WebDriverTransportError("text","headers","remote-disconnect"),None,"window","team-ui-read-task-assigned-text-headers-remote-disconnect"),
            ("team-enabled","#team-setup-status",modal,ui.WebDriverTransportError("text","body","incomplete-read"),None,"window","team-ui-read-team-enabled-text-body-incomplete-read"),
            ("team-enabled","#team-setup-status",modal,ui.WebDriverTransportError("click","headers","remote-disconnect"),None,"window","team-ui-read-team-enabled-click-headers-remote-disconnect"),
            ("team-enabled","#team-setup-status",modal,ui.WebDriverTransportError("elements","headers","remote-disconnect"),ValueError("team-ui-ownership-changed"),"window","team-ui-ownership-changed"),
            ("team-enabled","#team-setup-status",modal,ui.WebDriverTransportError("elements","headers","remote-disconnect"),None,"different","team-ui-readback-session-changed"),
            ("team-enabled","#team-setup-status",modal,ui.WebDriverTransportError("elements","headers","remote-disconnect"),None,"window","team-ui-read-team-enabled-elements-headers-remote-disconnect"),
        ):
            client=ui.WebDriver(Path("/usr/bin/pixh"));client.session="session"
            recheck=Mock(side_effect=ownership)
            with self.subTest(expected=expected),patch.object(client,"element",side_effect=error) as element, \
                 patch.object(client,"window",return_value=handle) as window, \
                 patch.object(client,"act") as action,patch.object(client,"start") as start:
                with self.assertRaisesRegex(ValueError,"^"+expected+"$"):
                    driver.wait_ui_readback(client,selector,("expected",),stage,recheck,"window",disp)
                self.assertEqual(element.call_count,2 if expected=="team-ui-read-team-enabled-elements-headers-remote-disconnect" else 1)
                action.assert_not_called();start.assert_not_called()
                self.assertIsNone(client._readback_deadline)
        client=ui.WebDriver(Path("/usr/bin/pixh"));client.session="session"
        error=ui.WebDriverTransportError("elements","headers","remote-disconnect")
        recheck=Mock(side_effect=lambda:setattr(client,"session","another"))
        with patch.object(client,"element",side_effect=error),patch.object(client,"window") as window:
            with self.assertRaisesRegex(ValueError,"team-ui-readback-session-changed"):
                driver.wait_ui_readback(client,"#team-setup-status",("expected",),"team-enabled",recheck,"window",modal)
            window.assert_not_called()

    def test_enabled_read_failure_identifies_exact_control_before_any_action(self):
        err=ui.WebDriverTransportError("enabled","headers","remote-disconnect")
        for kind,selector,args,observations,expected in (
            ("click","#team-setup-refresh",(),[True,err],"webdriver-click-team-setup-refresh-wait-enabled-headers-remote-disconnect"),
            ("click","#team-action-send-123456789",(),[True,err],"webdriver-click-team-action-send-wait-enabled-headers-remote-disconnect"),
            ("enter","#catalog-field-roleLabel",(ui.ROLE,),[True,err],"webdriver-enter-catalog-field-role-label-wait-enabled-headers-remote-disconnect"),
            ("select","#catalog-field-memberId",('#catalog-field-memberId option[value="5"]',"5","member"),[True,True,"member",err],"webdriver-select-catalog-field-member-id-option-enabled-headers-remote-disconnect"),
        ):
            client=ui.WebDriver(Path("/usr/bin/pixh"));recheck=Mock()
            with self.subTest(expected=expected),patch.object(client,"element",return_value="item"), \
                 patch.object(client,"property",side_effect=observations),patch.object(client,"act") as action:
                with self.assertRaisesRegex(ValueError,"^"+expected+"$"):
                    getattr(client,kind)(selector,*args,recheck)
                action.assert_not_called();recheck.assert_not_called()
        client=ui.WebDriver(Path("/usr/bin/pixh"));recheck=Mock()
        label=ui.labels("#team-setup-refresh")[0]
        with patch.object(client,"element",return_value="item"), \
             patch.object(client,"property",side_effect=[True,True,label,True,err]),patch.object(client,"act") as action:
            with self.assertRaisesRegex(ValueError,"^webdriver-click-team-setup-refresh-before-act-enabled-headers-remote-disconnect$"):
                client.click("#team-setup-refresh",recheck)
            recheck.assert_called_once();action.assert_not_called()

    def test_transport_failure_during_or_after_action_is_not_replayed(self):
        client=ui.WebDriver(Path("/usr/bin/pixh"));label=ui.labels("#team-setup-refresh")[0]
        err=ui.WebDriverTransportError("click","headers","remote-disconnect")
        with patch.object(client,"element",return_value="item"), \
             patch.object(client,"property",side_effect=[True,True,label,True,True,label]), \
             patch.object(client,"act",side_effect=err) as action:
            with self.assertRaisesRegex(ValueError,"^webdriver-click-team-setup-refresh-action-click-headers-remote-disconnect$"):
                client.click("#team-setup-refresh",Mock())
            action.assert_called_once_with("click","item")
        err=ui.WebDriverTransportError("value","headers","remote-disconnect")
        with patch.object(client,"element",return_value="item"), \
             patch.object(client,"property",side_effect=[True,True,True,True,err]),patch.object(client,"act") as action:
            with self.assertRaisesRegex(ValueError,"^webdriver-enter-provider-model-after-clear-value-headers-remote-disconnect$"):
                client.enter("#provider-model",ui.MODEL,Mock())
            action.assert_called_once_with("clear","item")
        with patch.object(client,"element",return_value="item"), \
             patch.object(client,"property",side_effect=[True,ValueError("webdriver-http-enabled-status-500")]), \
             patch.object(client,"act") as action:
            with self.assertRaisesRegex(ValueError,"^webdriver-click-team-setup-refresh-wait-enabled-status-500$"):
                client.click("#team-setup-refresh",Mock())
            action.assert_not_called()

    def test_execution_enable_only_recovers_one_failed_enabled_read_before_click(self):
        client=ui.WebDriver(Path("/usr/bin/pixh"));client.session="session"
        permit=ui.ExecutionEnableObservation("session","window")
        selector="#team-execution-enable";label=ui.labels(selector)[0]
        err=ui.WebDriverTransportError("enabled","headers","remote-disconnect")
        order=[];values=iter([True,err,True,True,label,True,True,label])
        def prop(item,name):
            order.append(name)
            value=next(values)
            if isinstance(value,Exception):raise value
            return value
        recheck=Mock(side_effect=lambda:order.append("owner"))
        with patch.object(client,"element",return_value="item") as element, \
             patch.object(client,"property",side_effect=prop), \
             patch.object(client,"window",side_effect=lambda:order.append("window") or "window"), \
             patch.object(client,"act",side_effect=lambda *args:order.append("act")) as action, \
             patch.object(client,"start") as start:
            client.click(selector,recheck,enabled_observation=permit)
            self.assertEqual(order,["displayed","enabled","owner","window","owner","displayed","enabled",
                "owner","window","owner","text","owner","displayed","enabled","text","act"])
            action.assert_called_once_with("click","item");start.assert_not_called()
            self.assertEqual(element.call_count,3)
            self.assertIsNone(client._readback_deadline)
            with self.assertRaisesRegex(ValueError,"webdriver-execution-enable-observation-scope"):
                client.click(selector,recheck,enabled_observation=permit)
            action.assert_called_once()

    def test_execution_enable_recovery_refuses_changed_identity_element_and_second_disconnect(self):
        selector="#team-execution-enable"
        err=ui.WebDriverTransportError("enabled","headers","remote-disconnect")
        for name,elems,props,windows,owner,expected in (
            ("window-before",["item"],[True,err],["new"],None,"webdriver-execution-enable-observation-identity"),
            ("owner-before",["item"],[True,err],["window"],ValueError("team-ui-ownership-changed"),"team-ui-ownership-changed"),
            ("element-replaced",["item","other"],[True,err],["window"],None,"webdriver-execution-enable-observation-element"),
            ("element-hidden",["item","item"],[True,err,False],["window"],None,"webdriver-execution-enable-observation-element"),
            ("second-disconnect",["item","item"],[True,err,True,err],["window"],None,"webdriver-click-team-execution-enable-wait-enabled-headers-remote-disconnect"),
            ("window-after",["item","item"],[True,err,True,True],["window","new"],None,"webdriver-execution-enable-observation-identity"),
            ("unrelated-transport",["item"],[True,ui.WebDriverTransportError("enabled","body","remote-disconnect")],["window"],None,"webdriver-click-team-execution-enable-wait-enabled-body-remote-disconnect"),
            ("bad-status-line",["item"],[True,ui.WebDriverTransportError("enabled","headers","bad-status-line")],["window"],None,"webdriver-click-team-execution-enable-wait-enabled-headers-bad-status-line"),
        ):
            client=ui.WebDriver(Path("/usr/bin/pixh"));client.session="session"
            permit=ui.ExecutionEnableObservation("session","window")
            with self.subTest(name=name),patch.object(client,"element",side_effect=elems), \
                 patch.object(client,"property",side_effect=props),patch.object(client,"window",side_effect=windows), \
                 patch.object(client,"act") as action,patch.object(client,"start") as start:
                with self.assertRaisesRegex(ValueError,"^"+expected+"$"):
                    client.click(selector,Mock(side_effect=owner),enabled_observation=permit)
                action.assert_not_called();start.assert_not_called()
                self.assertIsNone(client._readback_deadline)
        client=ui.WebDriver(Path("/usr/bin/pixh"));client.session="session"
        with patch.object(client,"element") as element:
            with self.assertRaisesRegex(ValueError,"webdriver-execution-enable-observation-scope"):
                client.click("#team-setup-enable",Mock(),
                             enabled_observation=ui.ExecutionEnableObservation("session","window"))
            element.assert_not_called()

    def test_execution_enable_recovery_requires_same_session_and_deadline(self):
        selector="#team-execution-enable"
        err=ui.WebDriverTransportError("enabled","headers","remote-disconnect")
        client=ui.WebDriver(Path("/usr/bin/pixh"));client.session="session"
        permit=ui.ExecutionEnableObservation("session","window")
        with patch.object(client,"element",return_value="item"),patch.object(client,"property",side_effect=[True,err]), \
             patch.object(client,"window") as window,patch.object(client,"act") as action:
            with self.assertRaisesRegex(ValueError,"webdriver-execution-enable-observation-identity"):
                client.click(selector,Mock(side_effect=lambda:setattr(client,"session","different")),enabled_observation=permit)
            window.assert_not_called();action.assert_not_called()
        client.session="session";permit=ui.ExecutionEnableObservation("session","window")
        with patch.object(client,"element",return_value="item"),patch.object(client,"property",side_effect=[True,err]), \
             patch.object(client,"window") as window,patch.object(client,"act") as action:
            with self.assertRaisesRegex(ValueError,"webdriver-execution-enable-observation-identity"):
                client.click(selector,Mock(side_effect=lambda:setattr(client,"_readback_deadline",0)),enabled_observation=permit)
            window.assert_not_called();action.assert_not_called()

    def test_explicit_loopback_dispatch_and_linux_only_install_hook(self):
        fixture=acceptance_tests.Tests();args=fixture.context();args[1]["inputs"]["linux_loopback"]="true"
        from team_execution_acceptance import admit
        self.assertTrue(admit(*args)["linuxLoopbackRequested"])
        args[1]["inputs"]["linux_loopback"]=1
        with self.assertRaises(ValueError):admit(*args)
        with patch("sys.argv",["program","--platform","linux-x64","--team-execution-acceptance",
                               "--normal-launch","--system-install","--team-execution-loopback"]), \
             patch.dict(os.environ,{},clear=True):
            with self.assertRaisesRegex(ValueError,"candidate-team-loopback-mode"):candidate.main()
        with patch("sys.argv",["program","--platform","windows-x64","--team-execution-acceptance",
                               "--normal-launch","--system-install","--team-execution-loopback"]), \
             patch.dict(os.environ,{"PIXH_RUN_INSTALLED_TEAM_LOOPBACK":"1"},clear=True):
            with self.assertRaisesRegex(ValueError,"candidate-team-loopback-mode"):candidate.main()
        with patch.object(install,"guard") as guard:
            with self.assertRaisesRegex(ValueError,"team-ui-install-mode"):
                install.verify_system_install(Path("/tmp/pkg"),{},{},"windows-x64",Path("/tmp/work"),
                    (1,"0"*64),None,Path("/tmp/native"),{},product_runtime=True,team_execution_loopback=True)
            guard.assert_not_called()

    def test_launch_receipt_exact_hash_binding_and_no_publication(self):
        args=acceptance_tests.Tests().context();args[1]["inputs"]["linux_loopback"]="true"
        from team_execution_acceptance import admit
        from reset_candidate_policy import sha,canonical
        ctx=admit(*args);build={"nativeSha256":"a"*64};asset=(3,"b"*64)
        receipt={k:ctx[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint")}
        receipt.update(schema="pixh-installed-team-execution-loopback-v1",nativeSha256=build["nativeSha256"],
            assetSha256=asset[1],buildReceiptSha256=sha(canonical(build)),
            actualNativeDialogs=True,zeroPostBeforeApproval=True,exactPosts=2,
            requestSha256=[digest(request_bytes(i)).hex() for i in (0,1)],durableAcceptedResult=True,
            durableRemoteUnknownWithoutReply=True,sameInstalledBinaryReopenNoReplay=True,publicationAuthorized=False,
            tools={"tauriDriverVersion":"2.1.0","tauriDriverSha256":"c"*64,"webkitPackageVersion":"2.52.6",
                   "webkitDriverSha256":"d"*64})
        self.assertEqual(launcher.validate(receipt,ctx,build,asset),receipt)
        for key,bad in (("nativeSha256","e"*64),("actualNativeDialogs",False),
                        ("exactPosts",3),("publicationAuthorized",True)):
            changed=dict(receipt);changed[key]=bad
            with self.subTest(key=key),self.assertRaises(ValueError):launcher.validate(changed,ctx,build,asset)

    def test_no_egress_namespace_policy(self):
        facts=[1000,(0,0),"1","net:[1]","net:[2]",[(1,"lo")],
               [{"ifname":"lo","flags":["UP","LOOPBACK"],"addr_info":[{"local":"127.0.0.1","prefixlen":8}]}],
               [{"dst":"127.0.0.0/8","dev":"lo"}]]
        self.assertEqual(ui.safe_loopback_facts(*facts),"net:[1]")
        for i,bad in ((0,0),(1,(1,0)),(2,"0"),(4,"net:[1]"),(5,[(1,"lo"),(2,"eth0")]),
                      (7,[{"dst":"default","dev":"lo"}])):
            args=facts.copy();args[i]=bad
            with self.subTest(i=i),self.assertRaises(ValueError):ui.safe_loopback_facts(*args)


if __name__=="__main__":unittest.main()
