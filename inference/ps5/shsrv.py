#!/usr/bin/env python3
"""Runs commands in a console's shell server (shsrv, port 2323) and prints their output.

    python3 inference/ps5/shsrv.py <console address> "<command>" ["<command>" ...]

shsrv is a line-based shell: each command is typed after the previous one's output had
`--wait` seconds to arrive. What shsrv prints before its first prompt (a banner naming the
console) is left out.
"""

import argparse
import re
import socket
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("host", help="the console's address")
    parser.add_argument("commands", nargs="+", help="the commands to run, in order")
    parser.add_argument("--port", type=int, default=2323)
    parser.add_argument("--wait", type=float, default=5.0, help="seconds each command is given")
    args = parser.parse_args()

    with socket.create_connection((args.host, args.port), timeout=10) as shell:
        time.sleep(2)
        for command in args.commands + ["exit"]:
            shell.sendall((command + "\r\n").encode())
            time.sleep(args.wait)
        shell.settimeout(3)
        received = b""
        try:
            while chunk := shell.recv(65536):
                received += chunk
        except OSError:
            pass
    text = re.sub(r"\x1b\[[0-9;]*[a-zA-Z]", "", received.decode(errors="replace")).replace("\r", "")
    prompt = text.find("/$")
    print(text[prompt:] if prompt >= 0 else "")


if __name__ == "__main__":
    main()
