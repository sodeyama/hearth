"""Exercise setup as an isolated command consumer. Requires only a built hearth."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
HEARTH = Path(os.environ.get("HEARTH_BIN_DIR", ROOT / "target/debug")) / "hearth"


def invoke(home, args, *, status=0, stdin=None, env=None):
    result = subprocess.run(
        [HEARTH, *args, "--json"], text=True,
        input=json.dumps(stdin) if stdin is not None else None,
        stdin=subprocess.DEVNULL if stdin is None else None,
        cwd=home.parent, capture_output=True, timeout=20,
        env={"HEARTH_HOME": str(home), **(env or {})},
    )
    assert result.returncode == status, (args[:2], result.returncode, result.stderr)
    assert not result.stderr
    assert "SECRET-EXAMPLE" not in result.stdout
    response = json.loads(result.stdout)
    assert response["version"] == 1 and response["ok"] == (status == 0)
    return response["data" if status == 0 else "error"]


WORKFLOW = {
    "schema": "hearth config schema", "plan": "hearth setup plan",
    "validate": "hearth config validate", "diff": "hearth config diff",
    "apply": "hearth setup apply", "receipt": "hearth operation status",
    "saved": "hearth setup status", "diagnose": "hearth doctor",
}


def discover(text):
    try:
        answer = json.loads(text)
    except ValueError:
        return None
    if not isinstance(answer, dict) or answer.get("version") != 1 or answer.get("ok") is not True:
        return None
    data = answer.get("data")
    if not isinstance(data, dict):
        return None
    flow = data.get("setup")
    if not isinstance(flow, dict) or flow.get("version") != 1 or flow.get("intake") != "off":
        return None
    if flow.get("commands") != WORKFLOW or flow.get("approval", {}).get("automatic") is not False:
        return None
    if data.get("capabilities", {}).get("managed_intake") is not False:
        return None
    commands = data.get("commands")
    if not isinstance(commands, list) or not all(isinstance(c, dict) for c in commands):
        return None
    index = {c.get("path"): c for c in commands}
    if len(index) != len(commands) or not set(WORKFLOW.values()).issubset(index):
        return None
    return index


class Installer:
    def __init__(self, folder):
        self.folder = folder
        catalog = invoke(folder / "help-only", ["-h"])
        annotated = invoke(folder / "other", ["--help"], env={
            "HOME": "SECRET-EXAMPLE", "HEARTH_IDENTITY": "SECRET-EXAMPLE",
            "HEARTH_BROKER": "SECRET-EXAMPLE", "HEARTH_INBOX": "SECRET-EXAMPLE",
        })
        assert annotated == catalog
        assert catalog["capabilities"]["worker_diagnostics_version"] == 1
        assert not list(folder.iterdir())
        self.commands = discover(json.dumps({"version": 1, "ok": True, "data": catalog}))
        assert self.commands is not None
        self.schema = {f["key"]: f for f in catalog["settings"]}
        self.flow = catalog["setup"]
        self.errors = {e["exit"]: e for e in self.flow["errors"]}
        assert set(self.errors) == {2, 3, 4, 5, 6, 7}
        assert self.flow == invoke(folder / "focused", ["help", "setup"])["setup"]
        for broken in [
            {**catalog, "setup": {}},
            {**catalog, "setup": {**self.flow, "commands": {**WORKFLOW, "plan": "hearth approve"}}},
            {**catalog, "commands": [c for c in catalog["commands"] if c["path"] != WORKFLOW["receipt"]]},
            {**catalog, "capabilities": {"managed_intake": True}},
        ]:
            assert discover(json.dumps({"version": 1, "ok": True, "data": broken})) is None
        assert not list(folder.iterdir())
        self.plans = {}
        self.done = {}

    def request(self, host, path, *args, **kwargs):
        entry = self.commands["hearth " + path]
        flags = {arg["long"] for arg in entry["arguments"]}
        assert {"profile", "json"} <= flags
        assert all(s[2:] in flags for s in args if s.startswith("--"))
        argv = [*path.split(), "--profile", "lab", *args]
        result = invoke(self.folder / host, argv, **kwargs)
        if code := kwargs.get("status", 0):
            assert result["code"] == self.errors[code]["code"]
            assert result["next_action"] == self.errors[code]["next_action"]
            assert result["retryable"] is False
        return result

    def step(self, host, name, *args, **kwargs):
        path = self.flow["commands"][name]
        assert path == WORKFLOW[name]
        return self.request(host, path.removeprefix("hearth "), *args, **kwargs)

    def review_gate(self):
        host = "needs-owner"
        plan = self.step(host, "plan", "--role", "worker", "--set", "worker.autostart=true")
        assert plan[self.flow["approval"]["field"]] is True
        req = plan["request_id"]
        assert self.step(host, "receipt", req)["status"] == "approval_required"
        self.step(host, "apply", "--plan", "-", stdin=plan, status=7)
        assert self.step(host, "receipt", req)["status"] == "approval_required"
        self.step(host, "saved", status=3)
        self.step(host, "plan", "--role", "worker", "--set", "worker.slots=-1", status=2)

    def plan(self, host, roles, *changes):
        assert host not in self.done
        opts = ["--role", roles, "--if-revision", "0"]
        for change in changes:
            key = change.split("=", 1)[0]
            assert self.schema[key]["role"] in roles.split(",")
            opts.extend(["--set", change])
        plan = self.step(host, "plan", *opts)
        assert plan["previous_roles"] == [] and plan["intake"] == "off"
        assert not plan["approval_required"]
        assert set(plan["roles"]) == set(roles.split(","))
        assert self.step(host, "validate", "--plan", "-", stdin=plan)["valid"]
        assert self.step(host, "diff", "--plan", "-", stdin=plan)["changes"] == plan["changes"]
        self.plans[host] = plan

    def finish(self, host):
        if host in self.done:
            return
        plan = self.plans[host]
        result = self.step(host, "apply", "--plan", "-", stdin=plan)
        assert result["revision"] == 1 and result["intake"] == "off"
        receipt = self.step(host, "receipt", plan["request_id"])
        assert receipt == result
        assert self.step(host, "saved")["roles"] == plan["roles"]
        checks = self.step(host, "diagnose")
        assert checks["network_checked"] is False
        assert {c["role"] for c in checks["checks"]} == set(plan["roles"])
        assert all(c["next_action"] for c in checks["checks"])
        for row in checks["checks"]:
            if row["role"] == "worker":
                assert row["missing"] and row["next_action"] == "configure_worker_restrictions"
                mode = {"a": "dedicated", "b": "external"}.get(host, "unconfigured")
                handoff = {"a": "not_applicable", "b": "unverified"}.get(host, "unconfigured")
                assert ("reservation_unverified" in row["blocked_by"]) == (mode != "dedicated")
                assert row["intake"] == "off"
                assert row["managed_execution"] == {
                    "reservation": mode, "handoff": handoff, "supported": False,
                    "exclusive_pool": "unverified", "wake_fence": "unverified", "shutdown_bound_ms": None,
                }
            else:
                assert "managed_execution" not in row
        self.done[host] = receipt


def response_limit(root, identity, errors):
    from http.server import BaseHTTPRequestHandler, HTTPServer
    from threading import Thread
    home = root / "limited"
    guild = "guild.tokyo-oss-lab.example"
    reply = json.dumps({"member_id": "github:alice@" + guild, "balance_ncu": 0.0,
                        "reserved_ncu": 0.0, "open_cases": 0, "suspended": False}).encode()

    class Endpoint(BaseHTTPRequestHandler):
        def do_GET(self):
            assert self.path == "/v1/members/me"
            data = reply.ljust(self.server.size)
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            try:
                self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def log_message(self, *args):
            pass

    def run(*args, **kwargs):
        return invoke(home, [*args, "--profile", "probe"], **kwargs)

    with HTTPServer(("127.0.0.1", 0), Endpoint, bind_and_activate=False) as server:
        server.server_bind()
        base = f"http://127.0.0.1:{server.server_port}"
        plan = run("setup", "plan", "--role", "console", "--set", "console.broker=" + base,
                   "--set", "console.identity=" + identity)
        run("setup", "apply", "--plan", "-", stdin=plan)
        failure = run("doctor", "--connect", "--expect-broker", base,
                      "--expect-guild", guild, status=4)
        for field in ("code", "next_action"):
            assert failure[field] == errors[4][field]
        server.server_activate()
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            for size, code in ((65536, 0), (65537, 5)):
                server.size = size
                ack = run("doctor", "--connect", "--expect-broker", base,
                          "--expect-guild", guild, status=code)
                if code:
                    assert ack["code"] == "invalid_response"
                    assert ack["next_action"] == errors[code]["next_action"]
                else:
                    assert ack["checks"][0]["membership"] == "confirmed"
        finally:
            server.shutdown()
            thread.join(5)
            assert not thread.is_alive()


def existing_member(errors):
    from terminal import broker_fixture
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        home = root / "profiles"
        with broker_fixture(root) as (env, _, process, _, _):
            def request(*args, **kwargs):
                return invoke(home, [*args, "--profile", "desk"], **kwargs)

            plan = request("setup", "plan", "--role", "console",
                           "--set", "console.broker=" + env["HEARTH_BROKER"],
                           "--set", "console.identity=" + env["HEARTH_IDENTITY"],
                           "--set", "console.start_page=results")
            request("setup", "apply", "--plan", "-", stdin=plan)
            check = request("doctor", "--connect", "--expect-broker", env["HEARTH_BROKER"],
                            "--expect-guild", "guild.tokyo-oss-lab.example")
            assert check["checks"][0]["membership"] == "confirmed"
            base = {"HEARTH_HOME": str(home)}

            def member(*args, extra=None, code=0):
                result = subprocess.run([HEARTH, *args, "--profile", "desk"], cwd=root,
                                        env={**base, **(extra or {})}, capture_output=True,
                                        text=True, stdin=subprocess.DEVNULL, timeout=15)
                assert result.returncode == code, (args[0], result.stderr)
                return result.stdout

            status = json.loads(member("status", "--json"))
            assert status["ok"] and not status["jobs"]
            bad = {"HEARTH_IDENTITY": str(root / "missing")}
            assert not json.loads(member("balance", "--json", extra=bad, code=3))["ok"]
            override = member("balance", "--json", "--identity", env["HEARTH_IDENTITY"], extra=bad)
            assert json.loads(override)["ok"]
            assert "Console preference" in member("tui", "--once")
            member("tui", "--demo", "--once", code=2)
            response_limit(root, env["HEARTH_IDENTITY"], errors)
            assert process.poll() is None


def main():
    assert discover("Usage: hearth [OPTIONS]") is None
    assert discover('{"version":2,"ok":true,"data":{}}') is None
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        cli = Installer(root)
        cli.plan("solo", "controller,worker,console", "controller.domain=lab.example")
        cli.plan("control", "controller", "controller.domain=lab.example")
        cli.plan("desk", "console", "console.broker=https://guild.example",
                 "console.identity=SECRET-EXAMPLE", "console.refresh_secs=7")
        for host, mode in (("a", "dedicated"), ("b", "external")):
            cli.plan(host, "worker", f"worker.label={host}", f"worker.reservation={mode}")
        assert len({p["target"] for p in cli.plans.values()}) == 5
        for host in ("solo", "desk", "control", "a"):
            cli.finish(host)
        value = cli.request("desk", "config get", "console.refresh_secs", "--effective")
        assert value["value"] == 7 and value["observed"] is None
        assert cli.request("desk", "config get", "console.identity")["redacted"]
        before = (root / "a/profiles-v1/settings.db").stat().st_mtime_ns
        offline = root / "offline"
        (root / "b").rename(offline)
        unavailable = cli.request("b", "setup apply", "--plan", "-", stdin=cli.plans["b"], status=3)
        assert unavailable["code"] == "unavailable_or_denied"
        assert not (root / "b").exists()
        offline.rename(root / "b")
        wrong = cli.request("b", "setup apply", "--plan", "-", stdin=cli.plans["a"], status=6)
        assert wrong["code"] == "conflict_replan"
        for host in ("a", "b"):
            cli.finish(host)
        assert (root / "a/profiles-v1/settings.db").stat().st_mtime_ns == before
        cli.review_gate()
        assert len(cli.done) == 5
        for path in root.rglob("*"):
            assert not path.is_file() or path.name == "settings.db"
    existing_member(cli.errors)
    print("Setup passed for a combined host and four isolated role stores, plus a temporary Guild.")


if __name__ == "__main__":
    main()
