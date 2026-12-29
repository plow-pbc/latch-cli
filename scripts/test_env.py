#!/usr/bin/env python3
"""Keep the developer's Plow login out of test processes."""
import json
import os
from pathlib import Path
import re
import sys

BUILD = ("LATCH_BUILD_API_URL", "LATCH_BUILD_STATE_DIR", "LATCH_BUILD_CHANNEL")


def isolated():
    env = os.environ.copy()
    for key in (*BUILD, "PLOW_API_URL", "PLOW_API_BASE", "PLOW_AGENT_TOKEN", "PLOW_HOME",
                "LATCH_STATE_DIR", "LATCH_HOST", "LATCH_HOSTS", "LATCH_TEST_RELAY_URL"):
        env.pop(key, None)
    # Unsetting this would allow discovery of the VM's mounted credential.
    env["PLOW_TOKEN_FILE"] = "/dev/null/none"
    return env


def check_state(state):
    for name in ("config.json", "plow-url"):
        path = Path(state) / name
        if path.exists():
            text = path.read_text()
            url = json.loads(text)["api_url"] if name == "config.json" else text.strip()
            if not re.fullmatch(r"http://(localhost|127\.0\.0\.1|\[::1\])(:[0-9]+)?/?", url):
                sys.exit(f"{path}: tests require a loopback Plow login")


if __name__ == "__main__":
    command = sys.argv[1:]
    # Cargo also wraps ordinary cargo run. Only test executables live in deps.
    if Path(command[0]).parent.name == "deps":
        if any(name in os.environ for name in BUILD):
            sys.exit("cargo test: unset LATCH_BUILD_API_URL, LATCH_BUILD_STATE_DIR and LATCH_BUILD_CHANNEL before compiling")
    elif command[0] != "cargo":
        os.execv(command[0], command)
    for key in ("LATCH_GATEKEEPER_STATE", "LATCH_SUITE_HOST_STATE", "LATCH_GATE_HOST_STATE"):
        if key in os.environ:
            check_state(os.environ[key])
    os.execvpe(command[0], command, isolated())
