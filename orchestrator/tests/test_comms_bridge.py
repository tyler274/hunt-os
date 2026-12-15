"""Offline unit tests for HuntOS Gmail CLI and LinkedIn Messaging reply bridges."""

from __future__ import annotations

import io
import json
import unittest
from collections.abc import Mapping, Sequence
from dataclasses import replace
from typing import Any

from hunt_orchestrator import (
    LINKEDIN_BRIDGE_DOMAIN,
    ChannelKind,
    CommsBridgeError,
    EnvSecretProvider,
    EventStreamEmitter,
    GatedReplyDispatcher,
    GmailCliReplyBridge,
    LinkedInAuthMissingError,
    LinkedInMessagingApiAdapter,
    PauseReason,
    ReplyApprovalToken,
    ReplyDraft,
    SafetyPauseHalted,
    build_reply_draft_from_inbound,
    extract_greenhouse_security_code,
    extract_linkedin_thread_url,
    normalize_inbound_email,
)


def _linkedin_addr(local_part: str) -> str:
    return f"{local_part}@{LINKEDIN_BRIDGE_DOMAIN}"


class InboundNormalizationTests(unittest.TestCase):
    def test_linkedin_inmail_email_reply_bridge_parsing_and_threading(self) -> None:
        inmail_sender = _linkedin_addr("inmail-hit-reply")
        msg = normalize_inbound_email(
            message_id="<msg-li-001@example.com>",
            from_header=f"Technical Recruiter via LinkedIn <{inmail_sender}>",
            reply_to_header=f"Technical Recruiter <{inmail_sender}>",
            in_reply_to="<root-thread-000@example.com>",
            references="<root-thread-000@example.com> <prev-001@example.com>",
            subject="Systems Engineer role at Acme Silicon",
            body="Hi Candidate, reaching out from Acme Silicon regarding a Rust & CUDA opening.",
            received_at_epoch=1_797_300_000,
        )

        self.assertEqual(msg.channel, ChannelKind.LINKEDIN_INMAIL)
        self.assertTrue(msg.is_linkedin_email_bridge)
        self.assertEqual(msg.reply_to, inmail_sender)
        self.assertEqual(msg.in_reply_to, "<root-thread-000@example.com>")
        self.assertEqual(
            msg.references,
            ("<root-thread-000@example.com>", "<prev-001@example.com>"),
        )
        self.assertEqual(msg.sender_display_label, "Technical Recruiter via LinkedIn")
        self.assertEqual(msg.company_hint, "Acme Silicon")

    def test_linkedin_hit_reply_thread_url_extraction_and_reply_drafting(self) -> None:
        hit_reply_sender = _linkedin_addr("hit-reply")
        thread_url = "https://www.linkedin.com/messaging/thread/2-Y29udmVyc2F0aW9uLTEyMzQ1/"
        msg = normalize_inbound_email(
            message_id="<li-hit-reply-42@example.com>",
            from_header=f"Staff Recruiter via LinkedIn <{hit_reply_sender}>",
            reply_to_header=f"Staff Recruiter <{hit_reply_sender}>",
            in_reply_to="<li-root-01@example.com>",
            references="<li-root-01@example.com>",
            subject="Message replied: Systems Engineer opportunity at Example Labs",
            body=(
                "Thanks for the note! View and reply on LinkedIn: "
                f"{thread_url}."
            ),
            received_at_epoch=1_797_310_000,
        )

        self.assertEqual(msg.channel, ChannelKind.LINKEDIN_INMAIL)
        self.assertTrue(msg.is_linkedin_email_bridge)
        self.assertEqual(msg.reply_to, hit_reply_sender)
        self.assertEqual(msg.linkedin_thread_url, thread_url)
        self.assertEqual(extract_linkedin_thread_url(msg.body), thread_url)
        self.assertEqual(msg.company_hint, "Example Labs")

        draft = build_reply_draft_from_inbound(
            msg,
            draft_id="draft-hit-reply-01",
            body="Happy to chat Thursday afternoon.",
            company_slug="example-labs",
            opportunity_id="example-labs-101",
        )
        self.assertEqual(draft.channel, ChannelKind.LINKEDIN_INMAIL)
        self.assertEqual(draft.recipient, hit_reply_sender)
        self.assertEqual(draft.in_reply_to, "<li-hit-reply-42@example.com>")
        self.assertEqual(
            draft.references,
            ("<li-root-01@example.com>", "<li-hit-reply-42@example.com>"),
        )
        self.assertEqual(draft.thread_id, thread_url)
        self.assertTrue(draft.subject.startswith("Re: "))

        calls: list[list[str]] = []

        def fake_runner(cmd: Sequence[str], _env: Mapping[str, str]) -> tuple[int, str, str]:
            calls.append(list(cmd))
            return 0, json.dumps({"id": "gmail-li-reply-7"}), ""

        bridge = GmailCliReplyBridge(secrets=EnvSecretProvider({}), runner=fake_runner)
        dispatcher = GatedReplyDispatcher(adapter=bridge)
        staged = dispatcher.create_draft(draft)
        self.assertEqual(staged["status"], "draft_created")
        self.assertIn("--in-reply-to", calls[0])
        self.assertIn("<li-hit-reply-42@example.com>", calls[0])

        token = ReplyApprovalToken.approve_draft(draft, approved_at="2026-12-15T16:30:00Z")
        receipt = dispatcher.dispatch_reply(draft, token)
        self.assertEqual(receipt.external_message_id, "gmail-li-reply-7")
        self.assertEqual(calls[1][:3], ["gmail", "mutate", "send"])

    def test_linkedin_chat_digest_and_standard_email_classification(self) -> None:
        chat_sender = _linkedin_addr("messages-noreply")
        chat_msg = normalize_inbound_email(
            message_id="<msg-li-chat@example.com>",
            from_header=f"LinkedIn Messaging <{chat_sender}>",
            subject="New message from Hiring Manager at Example Systems",
            body="Would you like to chat this week?",
            received_at_epoch=1_797_300_100,
        )
        self.assertEqual(chat_msg.channel, ChannelKind.LINKEDIN_CHAT)
        self.assertTrue(chat_msg.is_linkedin_email_bridge)

        email_msg = normalize_inbound_email(
            message_id="<msg-email@example.com>",
            from_header="Recruiting Team <recruiting@example.com>",
            subject="Interview invitation at Example Corp",
            body="Let us schedule a 30-minute recruiter screen.",
            received_at_epoch=1_797_300_200,
        )
        self.assertEqual(email_msg.channel, ChannelKind.EMAIL)
        self.assertFalse(email_msg.is_linkedin_email_bridge)
        self.assertEqual(email_msg.company_hint, "Example Corp")

    def test_greenhouse_security_code_extraction_and_freshness_boundary(self) -> None:
        received_at = 1_797_300_000
        match = extract_greenhouse_security_code(
            subject="Security code for your Greenhouse application",
            body="Copy and paste this code into the security code field on your application: Ab34Cd56",
            received_at_epoch=received_at,
        )
        self.assertIsNotNone(match)
        assert match is not None
        self.assertEqual(match.code, "Ab34Cd56")

        # Exact freshness boundary (0s..600s inclusive) vs expired (601s) and negative skew (-1s).
        self.assertTrue(match.is_fresh(received_at, max_age_seconds=600))
        self.assertTrue(match.is_fresh(received_at + 600, max_age_seconds=600))
        self.assertFalse(match.is_fresh(received_at + 601, max_age_seconds=600))
        self.assertFalse(match.is_fresh(received_at - 1, max_age_seconds=600))

        # Non-security-code emails return None.
        non_code = extract_greenhouse_security_code(
            subject="Weekly newsletter",
            body="Thanks for subscribing to our engineering blog.",
            received_at_epoch=received_at,
        )
        self.assertIsNone(non_code)


class GatedReplyDispatchTests(unittest.TestCase):
    def _sample_inmail_draft(self) -> ReplyDraft:
        return ReplyDraft(
            draft_id="draft-li-01",
            channel=ChannelKind.LINKEDIN_INMAIL,
            recipient=_linkedin_addr("inmail-hit-reply"),
            subject="Re: Systems Engineer role at Acme Silicon",
            body="Thank you for reaching out. I would be happy to schedule an intro call.",
            in_reply_to="<msg-li-001@example.com>",
            references=("<root-000@example.com>", "<msg-li-001@example.com>"),
            thread_id="thread-acme-01",
            company_slug="acme-silicon",
            opportunity_id="acme-silicon-001",
        )

    def test_tamper_evident_approval_token_blocks_unapproved_and_modified_drafts(self) -> None:
        invoked: list[tuple[list[str], dict[str, str]]] = []

        def fake_runner(cmd: Sequence[str], env: Mapping[str, str]) -> tuple[int, str, str]:
            invoked.append((list(cmd), dict(env)))
            return 0, json.dumps({"id": "gmail-msg-999"}), ""

        secrets = EnvSecretProvider({"AGY_ACCOUNT": "work-account"})
        bridge = GmailCliReplyBridge(secrets=secrets, runner=fake_runner)
        dispatcher = GatedReplyDispatcher(adapter=bridge)
        draft = self._sample_inmail_draft()

        # Creating a draft uses `mutate create-draft` only (no outbound send).
        staged = dispatcher.create_draft(draft)
        self.assertEqual(staged["status"], "draft_created")
        self.assertEqual(len(invoked), 1)
        self.assertEqual(invoked[0][0][:3], ["gmail", "mutate", "create-draft"])
        self.assertEqual(invoked[0][1].get("AGY_ACCOUNT"), "work-account")
        self.assertIn("--in-reply-to", invoked[0][0])
        self.assertIn("--references", invoked[0][0])

        # 1. Missing approval token halts and NEVER calls transport.
        buf = io.StringIO()
        emitter = EventStreamEmitter(stream=buf)
        with self.assertRaises(SafetyPauseHalted) as ctx_none:
            dispatcher.dispatch_reply(draft, None, emitter=emitter)
        self.assertEqual(ctx_none.exception.event.reason, PauseReason.HUMAN_APPROVAL_REQUIRED)
        self.assertEqual(len(invoked), 1)

        # 2. Explicit approved=False token halts and NEVER calls transport.
        unapproved = ReplyApprovalToken(
            approved=False,
            draft_digest=draft.digest(),
            approved_at="2026-12-14T21:00:00Z",
        )
        with self.assertRaises(SafetyPauseHalted) as ctx_false:
            dispatcher.dispatch_reply(draft, unapproved, emitter=emitter)
        self.assertEqual(ctx_false.exception.event.reason, PauseReason.HUMAN_APPROVAL_REQUIRED)
        self.assertEqual(len(invoked), 1)

        # 3. Valid token paired with a tampered draft body halts and NEVER calls transport.
        valid_token = ReplyApprovalToken.approve_draft(draft, approved_at="2026-12-14T21:00:00Z")
        tampered_draft = replace(draft, body=draft.body + " Unapproved extra sentence.")
        with self.assertRaises(SafetyPauseHalted) as ctx_tampered:
            dispatcher.dispatch_reply(tampered_draft, valid_token, emitter=emitter)
        self.assertEqual(ctx_tampered.exception.event.reason, PauseReason.HUMAN_APPROVAL_REQUIRED)
        self.assertEqual(len(invoked), 1)

        pause_events = [json.loads(line) for line in buf.getvalue().splitlines() if line.strip()]
        self.assertEqual(len(pause_events), 3)
        self.assertTrue(all(ev["event_type"] == "safety_pause" for ev in pause_events))

        # 4. Valid unmodified draft + verified token dispatches cleanly with AGY_ACCOUNT + threading.
        receipt = dispatcher.dispatch_reply(draft, valid_token, emitter=emitter)
        self.assertEqual(receipt.adapter, "gmail_cli_reply_bridge")
        self.assertEqual(receipt.external_message_id, "gmail-msg-999")
        self.assertEqual(receipt.draft_digest, draft.digest())
        self.assertEqual(len(invoked), 2)
        send_cmd, send_env = invoked[1]
        self.assertEqual(send_cmd[:3], ["gmail", "mutate", "send"])
        self.assertEqual(send_env.get("AGY_ACCOUNT"), "work-account")
        self.assertIn("<msg-li-001@example.com>", send_cmd)
        self.assertIn("<root-000@example.com> <msg-li-001@example.com>", send_cmd)

    def test_linkedin_api_adapter_dispatches_with_oauth_and_fails_closed_when_missing(self) -> None:
        requests_made: list[tuple[str, dict[str, str], dict[str, Any]]] = []

        def fake_http_post(
            url: str,
            headers: Mapping[str, str],
            payload: Mapping[str, Any],
        ) -> tuple[int, dict[str, Any]]:
            requests_made.append((url, dict(headers), dict(payload)))
            return 201, {"id": "urn:li:message:777"}

        draft = ReplyDraft(
            draft_id="draft-li-chat-02",
            channel=ChannelKind.LINKEDIN_CHAT,
            recipient="urn:li:person:synthetic-recruiter",
            subject="Re: Systems Engineering Role",
            body="Thanks for connecting! Happy to share availability.",
            thread_id="urn:li:thread:555",
        )
        token = ReplyApprovalToken.approve_draft(draft, approved_at="2026-12-14T21:05:00Z")

        # Missing OAuth token fails closed with email-reply bridge fallback guidance.
        empty_secrets = EnvSecretProvider({})
        unauth_adapter = LinkedInMessagingApiAdapter(
            secrets=empty_secrets,
            http_post=fake_http_post,
        )
        unauth_dispatcher = GatedReplyDispatcher(adapter=unauth_adapter)
        with self.assertRaises(LinkedInAuthMissingError) as err_ctx:
            unauth_dispatcher.dispatch_reply(draft, token)
        self.assertIn("GmailCliReplyBridge", str(err_ctx.exception))
        self.assertEqual(len(requests_made), 0)

        # Non-HTTPS endpoint is rejected at construction time.
        with self.assertRaises(CommsBridgeError):
            LinkedInMessagingApiAdapter(endpoint_url="http://api.linkedin.com/v2/messages")

        # With OAuth token present in runtime env (not repo files), approved dispatch succeeds.
        synthetic_oauth = "li-oauth-" + "synthetic-token-value"
        auth_secrets = EnvSecretProvider({"LINKEDIN_OAUTH_TOKEN": synthetic_oauth})
        auth_adapter = LinkedInMessagingApiAdapter(
            secrets=auth_secrets,
            http_post=fake_http_post,
        )
        auth_dispatcher = GatedReplyDispatcher(adapter=auth_adapter)
        receipt = auth_dispatcher.dispatch_reply(draft, token)
        self.assertEqual(receipt.adapter, "linkedin_messaging_api")
        self.assertEqual(receipt.external_message_id, "urn:li:message:777")
        self.assertEqual(len(requests_made), 1)
        url, headers, payload = requests_made[0]
        self.assertTrue(url.startswith("https://"))
        self.assertEqual(headers["Authorization"], f"Bearer {synthetic_oauth}")
        self.assertEqual(payload["thread_id"], "urn:li:thread:555")


if __name__ == "__main__":
    unittest.main()
