from __future__ import annotations

import base64
import io
import json
import secrets
import ssl
import subprocess
import tarfile
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from typing import Any, cast

IMAGE = "stalwartlabs/stalwart:v1.3.1"
ADMIN_ACCOUNT = "d333333"
DOMAIN = "example.org"
STARTUP_TIMEOUT = 60.0
USERS = ("alice", "bob")


@dataclass(frozen=True)
class User:
    address: str
    password: str


@dataclass(frozen=True)
class Server:
    url: str
    imap_port: int
    users: dict[str, User]


def insecure_context() -> ssl.SSLContext:
    context = ssl.create_default_context()
    context.check_hostname = False
    context.verify_mode = ssl.CERT_NONE
    return context


def docker(*args: str, check: bool = True, stdin: bytes | None = None) -> str:
    result = subprocess.run(  # noqa: S603
        ["docker", *args],  # noqa: S607
        check=False,
        capture_output=True,
        input=stdin,
    )
    if check and result.returncode != 0:
        msg = f"docker {args[0]} failed: {result.stderr.decode().strip()}"
        raise RuntimeError(msg)
    return result.stdout.decode().strip()


def wait_until(probe: Any, timeout: float = STARTUP_TIMEOUT) -> None:  # noqa: ANN401
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            if probe():
                return
        except (OSError, urllib.error.URLError):
            pass
        time.sleep(0.5)
    msg = "Stalwart did not become ready"
    raise TimeoutError(msg)


def admin_call(port: int, password: str, calls: list[Any]) -> list[Any]:
    body = json.dumps(
        {"using": ["urn:ietf:params:jmap:core", "urn:stalwart:jmap"], "methodCalls": calls}
    ).encode()
    token = base64.b64encode(f"admin:{password}".encode()).decode()
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}/jmap/",
        data=body,
        headers={"Authorization": f"Basic {token}", "Content-Type": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=30) as response:  # noqa: S310
        responses = cast("list[Any]", json.load(response)["methodResponses"])
    for name, result, _ in responses:
        failed = result.get("notCreated") or result.get("notUpdated")
        if name == "error" or failed:
            msg = f"Stalwart refused {name}: {result}"
            raise RuntimeError(msg)
    return responses


def create(name: str, volume: str, env: dict[str, str], ports: dict[int, int]) -> None:
    args = ["create", "--name", name, "-v", f"{volume}:/var/lib/stalwart"]
    for key, value in env.items():
        args += ["-e", f"{key}={value}"]
    for host, container in ports.items():
        args += ["-p", f"{host}:{container}"]
    docker(*args, IMAGE)
    docker("cp", "-", f"{name}:/etc/stalwart/", stdin=config_archive())
    docker("start", name)


def config_archive() -> bytes:
    data = json.dumps({"@type": "RocksDb", "path": "/var/lib/stalwart/"}).encode()
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w") as archive:
        info = tarfile.TarInfo("config.json")
        info.size = len(data)
        archive.addfile(info, io.BytesIO(data))
    return buffer.getvalue()


def provision(port: int, password: str, users: dict[str, User]) -> None:
    accounts = {
        name: {
            "@type": "User",
            "name": name,
            "domainId": "#d",
            "credentials": {"0": {"@type": "Password", "secret": user.password}},
        }
        for name, user in users.items()
    }
    admin_call(
        port,
        password,
        [
            ["x:Domain/set", {"accountId": ADMIN_ACCOUNT, "create": {"d": {"name": DOMAIN}}}, "0"],
            ["x:Account/set", {"accountId": ADMIN_ACCOUNT, "create": accounts}, "1"],
            [
                "x:NetworkListener/set",
                {
                    "accountId": ADMIN_ACCOUNT,
                    "create": {
                        "https": {
                            "name": "https",
                            "protocol": "http",
                            "bind": {"[::]:443": True},
                            "implicitTls": True,
                        },
                        "imap": {
                            "name": "imap",
                            "protocol": "imap",
                            "bind": {"[::]:143": True},
                            "implicitTls": False,
                        },
                    },
                },
                "2",
            ],
            [
                "x:SystemSettings/set",
                {
                    "accountId": ADMIN_ACCOUNT,
                    "update": {
                        "singleton": {
                            "defaultHostname": f"mail.{DOMAIN}",
                            "defaultDomainId": "#d",
                            "services/jmap": {"hostname": "127.0.0.1", "cleartext": False},
                        }
                    },
                },
                "3",
            ],
        ],
    )


def start(name: str, imap_port: int, recovery_port: int) -> Server:
    volume = f"{name}-data"
    remove(name)
    password = secrets.token_hex(16)
    users = {user: User(f"{user}@{DOMAIN}", secrets.token_hex(12)) for user in USERS}
    recovery = {
        "STALWART_RECOVERY_MODE": "1",
        "STALWART_RECOVERY_ADMIN": f"admin:{password}",
    }
    create(name, volume, recovery, {recovery_port: 8080})
    wait_until(lambda: admin_call(recovery_port, password, []) == [])
    provision(recovery_port, password, users)
    docker("rm", "-f", name)
    create(name, volume, {}, {443: 443, imap_port: 143})
    context = insecure_context()

    def session_ready() -> bool:
        user = users[USERS[0]]
        token = base64.b64encode(f"{user.address}:{user.password}".encode()).decode()
        request = urllib.request.Request(
            "https://127.0.0.1/jmap/session", headers={"Authorization": f"Basic {token}"}
        )
        with urllib.request.urlopen(request, timeout=5, context=context) as response:  # noqa: S310
            return response.status == 200  # noqa: PLR2004

    wait_until(session_ready)
    return Server(url="https://127.0.0.1", imap_port=imap_port, users=users)


def remove(name: str) -> None:
    docker("rm", "-f", name, check=False)
    docker("volume", "rm", "-f", f"{name}-data", check=False)
