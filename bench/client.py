"""Call a registered tool via a fresh Codex thread. Does not submit a model turn."""

import json
import subprocess
from pathlib import Path


class Client:
    def __init__(self, binary=None):
        self.binary = binary
        self.counter = 0

    def request(self, method, **params):
        self.counter += 1
        req = {"method": method, "params": params, "id": self.counter}
        print(json.dumps(req), file=self.proc.stdin, flush=True)
        for line in self.proc.stdout:
            r = json.loads(line)
            if r.get("id") != self.counter or "method" in r:
                continue
            if "error" in r:
                raise RuntimeError(r["error"]["message"][:400])
            return r["result"]
        raise RuntimeError("Codex stopped")

    def __enter__(self):
        cmd = ["codex", "app-server"]
        if self.binary is not None:
            cmd.extend(
                [
                    "-c",
                    "mcp_servers.sky_swarm.command="
                    + json.dumps(str(self.binary.resolve(strict=True))),
                ]
            )
        self.proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            stderr=subprocess.DEVNULL,
        )
        try:
            self.request(
                "initialize",
                clientInfo={"name": "sky_swarm_bench", "version": "0.6.0"},
                capabilities={"experimentalApi": True},
            )
            print('{"method":"initialized"}', file=self.proc.stdin, flush=True)
            ctx = self.request(
                "thread/start",
                cwd=str(Path.cwd()),
                model="gpt-6.3-astra",
                ephemeral=True,
                approvalPolicy="never",
            )
            self.thread_id = ctx["thread"]["id"]
            self.model = ctx["model"]
            status = self.request(
                "mcpServerStatus/list",
                threadId=self.thread_id,
                serverName="sky_swarm",
                detail="toolsAndAuthOnly",
            )
            (server,) = status["data"]
            self.schemas = server["tools"]
            self.tools = sorted(self.schemas)
            if "swarm_run" not in self.tools:
                raise RuntimeError("sky_swarm missing in Codex")
            return self
        except BaseException:
            self.__exit__()
            raise

    def call(self, tool, **arguments):
        r = self.request(
            "mcpServer/tool/call",
            threadId=self.thread_id,
            server="sky_swarm",
            tool=tool,
            arguments=arguments,
        )
        data = json.loads(r["content"][0]["text"])
        if r.get("isError") and "summary" not in data:
            raise RuntimeError(str(data)[:500])
        return data

    def __exit__(self, *_):
        self.proc.stdin.close()
        try:
            self.proc.wait(timeout=6)
        except subprocess.TimeoutExpired:
            self.proc.terminate()
            self.proc.wait(timeout=6)
        self.proc.stdout.close()


if __name__ == "__main__":
    with Client() as c:
        print(c.model, c.tools, flush=True)
        print(c.call("swarm_plan", project=str(Path("examples/tiny").resolve())))
        print(
            c.call(
                "swarm_reverse",
                kind="js",
                path=str(Path("examples/tiny/original").resolve()),
                source="clip.js",
                symbol="clip",
            )["function"]
        )
