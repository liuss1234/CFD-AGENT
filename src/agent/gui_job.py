"""Runs in a private namespace in the GUI process. Publish only complete JSON."""
import contextlib
import io
import json
import os
import time
import traceback


def publish(state, **extra):
    temp = filename + "." + meta["token"] + ".tmp"
    with open(temp, "w", encoding="utf-8") as stream:
        json.dump(dict(meta, state=state, **extra), stream, ensure_ascii=False)
    os.replace(temp, filename)


class Output(io.StringIO):
    def write(self, data):
        if self.tell() < 16384:
            super().write(data[:16384 - self.tell()])
        return len(data)


publish("running", pid=os.getpid())
started = time.monotonic()
try:
    host = meta["host"]
    if host.startswith("gui-") and host[4:].isdigit() and int(host[4:]) != os.getpid():
        raise RuntimeError("GUI process differs from the selected host")
    helper_scope = {}
    exec(helpers, helper_scope)
    scope["qagent"] = helper_scope["QAgent"]()
    captured = Output()
    with contextlib.redirect_stdout(captured), contextlib.redirect_stderr(captured):
        exec(compile(source, "<qflux_execute>", "exec"), scope, scope)
except BaseException:
    publish("failed", error=traceback.format_exc()[-8192:], seconds=time.monotonic()-started)
    raise
else:
    publish("done", output=captured.getvalue(), seconds=time.monotonic()-started)
