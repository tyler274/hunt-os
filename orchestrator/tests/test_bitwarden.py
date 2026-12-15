"""Offline unit tests for HuntOS Bitwarden CLI (`bw`) Credential Vault Provider."""

from __future__ import annotations

import base64
import json
import unittest
from collections.abc import Mapping, Sequence
from typing import Any

from hunt_orchestrator.bitwarden import (
    BitwardenLockedError,
    BitwardenUnavailableError,
    BitwardenVault,
    CommandResult,
    PortalCredentialRef,
    TransientPortalCredential,
    VaultStatus,
    normalize_domain,
)


class _FakeBwRunner:
    """In-memory mock for `bw` CLI covering status, list, get, generate, encode, create, sync."""

    def __init__(
        self,
        *,
        status_value: str = "unlocked",
        server_url: str | None = "https://vault.bitwarden.com",
        installed: bool = True,
        items: list[dict[str, Any]] | None = None,
        folders: list[dict[str, Any]] | None = None,
        generated_password: str = "Sup3r!Strong#Workday99Aa",
    ) -> None:
        self.status_value = status_value
        self.server_url = server_url
        self.installed = installed
        self.items: list[dict[str, Any]] = list(items or [])
        self.folders: list[dict[str, Any]] = list(folders or [])
        self.generated_password = generated_password
        self.calls: list[tuple[list[str], str | None]] = []
        self.synced = False

    def __call__(
        self,
        args: Sequence[str],
        env: Mapping[str, str],
        input_text: str | None,
        timeout: float,
    ) -> CommandResult:
        del timeout
        argv = list(args)
        self.calls.append((argv, input_text))
        if not self.installed:
            raise BitwardenUnavailableError("Bitwarden CLI (`bw`) is not installed on PATH.")

        # Ensure BW_SESSION is never leaked on argv.
        assert "--session" not in argv, "BW_SESSION must be passed via env, never --session argv!"

        sub = argv[1:]
        if sub == ["status"]:
            return CommandResult(
                returncode=0,
                stdout=json.dumps(
                    {
                        "serverUrl": self.server_url,
                        "status": self.status_value,
                        "userEmail": "candidate@example.test",
                    }
                ),
            )

        if sub[:2] == ["list", "items"]:
            if not env.get("BW_SESSION"):
                return CommandResult(returncode=1, stderr="Vault is locked.")
            return CommandResult(returncode=0, stdout=json.dumps(self.items))

        if sub[:2] == ["get", "password"]:
            item_id = sub[2]
            for item in self.items:
                if item.get("id") == item_id:
                    return CommandResult(returncode=0, stdout=item["login"]["password"] + "\n")
            return CommandResult(returncode=1, stderr="Not found.")

        if sub[:1] == ["generate"]:
            return CommandResult(returncode=0, stdout=self.generated_password + "\n")

        if sub == ["encode"]:
            raw = (input_text or "").encode("utf-8")
            return CommandResult(returncode=0, stdout=base64.b64encode(raw).decode("ascii"))

        if sub[:2] == ["list", "folders"]:
            return CommandResult(returncode=0, stdout=json.dumps(self.folders))

        if sub == ["create", "folder"]:
            decoded = json.loads(base64.b64decode(input_text or "").decode("utf-8"))
            folder = {"id": f"folder-{len(self.folders) + 1}", "name": decoded["name"]}
            self.folders.append(folder)
            return CommandResult(returncode=0, stdout=json.dumps(folder))

        if sub == ["create", "item"]:
            decoded = json.loads(base64.b64decode(input_text or "").decode("utf-8"))
            created = dict(decoded)
            created["id"] = f"item-{len(self.items) + 1}"
            self.items.append(created)
            return CommandResult(returncode=0, stdout=json.dumps(created))

        if sub == ["sync"]:
            self.synced = True
            return CommandResult(returncode=0, stdout="Syncing complete.\n")

        return CommandResult(returncode=1, stderr=f"Unexpected bw command: {sub}")


class BitwardenVaultTests(unittest.TestCase):
    def test_status_parses_unlocked_locked_unauthenticated_and_unavailable(self) -> None:
        for raw, expected in (
            ("unlocked", VaultStatus.UNLOCKED),
            ("locked", VaultStatus.LOCKED),
            ("unauthenticated", VaultStatus.UNAUTHENTICATED),
        ):
            runner = _FakeBwRunner(status_value=raw, server_url="https://vault.example.test")
            vault = BitwardenVault(env={"BW_SESSION": "synthetic-session-token"}, runner=runner)
            st = vault.status()
            self.assertTrue(st.installed)
            self.assertEqual(st.status, expected)
            self.assertEqual(st.server_url, "https://vault.example.test")
            public_dict = st.to_public_dict()
            self.assertNotIn("userEmail", public_dict)
            self.assertNotIn("candidate@example.test", json.dumps(public_dict))

        missing_runner = _FakeBwRunner(installed=False)
        missing_vault = BitwardenVault(env={}, runner=missing_runner)
        missing_st = missing_vault.status()
        self.assertFalse(missing_st.installed)
        self.assertEqual(missing_st.status, VaultStatus.UNAVAILABLE)
        self.assertIsNone(missing_st.server_url)

    def test_find_login_and_get_password_require_unlocked_and_session(self) -> None:
        items = [
            {
                "id": "bw-nvidia-1",
                "type": 1,
                "name": "NVIDIA Workday",
                "login": {
                    "username": "candidate@example.test",
                    "password": "Secret!Password#99",
                    "uris": [{"uri": "https://nvidia.wd5.myworkdayjobs.com/en-US/NVIDIAExternalCareerSite"}],
                },
            }
        ]
        # Missing BW_SESSION fails closed with BitwardenLockedError
        locked_runner = _FakeBwRunner(status_value="unlocked", items=items)
        locked_vault = BitwardenVault(env={}, runner=locked_runner)
        with self.assertRaises(BitwardenLockedError):
            locked_vault.find_login("nvidia.wd5.myworkdayjobs.com")

        # Unlocked + BW_SESSION finds matching ref without exposing password
        runner = _FakeBwRunner(status_value="unlocked", items=items)
        vault = BitwardenVault(env={"BW_SESSION": "synthetic-session-token"}, runner=runner)
        ref = vault.find_login(
            "https://nvidia.wd5.myworkdayjobs.com/NVIDIAExternalCareerSite/job/123",
            email="candidate@example.test",
        )
        self.assertIsNotNone(ref)
        assert ref is not None
        self.assertEqual(ref.item_id, "bw-nvidia-1")
        self.assertEqual(ref.username, "candidate@example.test")
        self.assertNotIn("Secret!Password#99", repr(ref))
        self.assertNotIn("Secret!Password#99", json.dumps(ref.to_public_dict()))

        # Non-matching email returns None
        self.assertIsNone(
            vault.find_login("nvidia.wd5.myworkdayjobs.com", email="other@example.test")
        )

        # Transient password fetch works strictly in memory
        pw = vault.get_password(ref.item_id)
        self.assertEqual(pw, "Secret!Password#99")

    def test_create_login_generates_encodes_creates_syncs_and_redacts_repr(self) -> None:
        runner = _FakeBwRunner(status_value="unlocked", generated_password="Gen3r@ted#Workday2026!Zz")
        vault = BitwardenVault(env={"BW_SESSION": "synthetic-session-token"}, runner=runner)

        cred = vault.create_login(
            name="Workday - intel.wd1.myworkdayjobs.com",
            url="https://intel.wd1.myworkdayjobs.com/External",
            username="candidate@example.test",
        )
        self.assertIsInstance(cred, TransientPortalCredential)
        self.assertTrue(runner.synced)
        self.assertEqual(cred.reveal_password(), "Gen3r@ted#Workday2026!Zz")

        # Redacting __repr__ and __str__ NEVER leak password or username
        self.assertNotIn("Gen3r@ted#Workday2026!Zz", repr(cred))
        self.assertNotIn("Gen3r@ted#Workday2026!Zz", str(cred))
        self.assertNotIn("candidate@example.test", repr(cred))
        self.assertIn("[REDACTED]", repr(cred))

        # Verify exact Bitwarden CLI command sequence
        subcommands = [argv[1:3] for argv, _ in runner.calls]
        self.assertIn(["generate", "-ulns"], subcommands)
        self.assertIn(["encode"], [argv[1:2] for argv, _ in runner.calls])
        self.assertIn(["create", "item"], subcommands)
        self.assertIn(["sync"], [argv[1:2] for argv, _ in runner.calls])

        # Verify created folder and login payload stored in Bitwarden
        self.assertEqual(len(runner.folders), 1)
        self.assertEqual(runner.folders[0]["name"], "Job Applications")
        self.assertEqual(len(runner.items), 1)
        self.assertEqual(runner.items[0]["folderId"], runner.folders[0]["id"])
        self.assertEqual(runner.items[0]["login"]["password"], "Gen3r@ted#Workday2026!Zz")

        # Clearing transient handle wipes the in-memory password
        cred.clear()
        self.assertEqual(cred.reveal_password(), "")

    def test_normalize_domain_handles_urls_and_www(self) -> None:
        self.assertEqual(
            normalize_domain("https://www.zeissgroup.wd3.myworkdayjobs.com/en-US/External"),
            "zeissgroup.wd3.myworkdayjobs.com",
        )
        self.assertEqual(normalize_domain("careers.amd.com"), "careers.amd.com")

    def test_portal_credential_ref_public_dict_has_no_password_key(self) -> None:
        ref = PortalCredentialRef(
            item_id="id-1",
            name="AMD Careers",
            username="candidate@example.test",
            uris=("https://careers.amd.com",),
        )
        self.assertNotIn("password", ref.to_public_dict())


if __name__ == "__main__":
    unittest.main()
