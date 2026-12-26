#!/usr/bin/env python3
"""Delegate an approved desktop task from Linux, optionally through Codex-390."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from dp import locate
from guide_session import attached_task


def tool_report(output):
    # Never infer success from an assistant summary or the Codex exit code.
    reports = []
    for line in output.splitlines():
        event = json.loads(line)
        item = event.get("item", {})
        if event.get("type") != "item.completed" or item.get("type") != "mcp_tool_call":
            continue
        if (item.get("server"), item.get("tool")) != ("desktop_pilot", "desktop_run_task"):
            raise ValueError("unexpected tool")
        result = item.get("result") or {}
        report = result.get("structured_content") or result.get("structuredContent")
        if not report:
            text, = result.get("content", [])
            report = json.loads(text["text"])
        if not isinstance(report, dict):
            raise ValueError("invalid report")
        reports.append(report)
    report, = reports
    return report


def delegate(paths, native, goal, home):
    config = "mcp_servers.desktop_pilot={command=" + json.dumps(str(paths["mcp"]))
    config += ",args=" + json.dumps(native, ensure_ascii=False)
    config += ",required=true,startup_timeout_sec=20,tool_timeout_sec=150}"
    cmd = ["codex-390", "-c", config, "-c", "features.shell_tool=false",
           "-c", "features.unified_exec=false", "exec", "--ephemeral", "--json",
           "--skip-git-repo-check", "-"]
    Path(home, "AGENTS.md").write_text(
        "仅调用 mcp__desktop_pilot__desktop_run_task 一次，goal 传用户完整原文。"
        "只报告 verified、回执、耗时或错误。不要重试或调用其他工具。", encoding="utf-8")
    start = time.monotonic()
    result = subprocess.run(cmd, cwd=home, env=dict(os.environ, CODEX_HOME=home),
                            input=goal.encode(), stdout=subprocess.PIPE)
    try:
        report = tool_report(result.stdout)
    except (ValueError, KeyError, TypeError, AttributeError):
        report = {"ok": False, "error": "missing_or_ambiguous_tool_result",
                  "next": "Inspect the application. Do not resend."}
    report["outer_ms"] = round((time.monotonic() - start) * 1000)
    print(json.dumps(report, ensure_ascii=False))
    return 0 if report.get("ok") is True and report.get("verified") is True else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--goal", action="store_true", help="Pass an authorized natural-language goal on stdin. DP plans and verifies. No scope or receipt flags.")
    source.add_argument("--desktop-task", help="Private profile. Read the exact goal as plain text on stdin.")
    source.add_argument("--open-app", choices=["powershell", "notepad", "explorer", "terminal",
                                                "textedit", "finder", "safari", "calculator"])
    source.add_argument("--auto", action="store_true", help="Discover controls and plan within an authorized scope")
    parser.add_argument("--request-id", help="Stable ID for --auto or --open-app")
    parser.add_argument("--app", action="append", default=[], help="Allowed foreground application, repeatable")
    parser.add_argument("--browser", action="store_true", help="Only act in a recognized foreground browser. Use the reported browser area unless restricted with --region.")
    parser.add_argument("--target-text", help="Click one unique browser OCR label once. No visual fallback.")
    parser.add_argument("--expect-screen", help="Unique new text inside the effective region, locally checked with OCR")
    parser.add_argument("--anchor", help="Exact unique visible label")
    parser.add_argument("--expect-label", help="Unique new receipt prefix")
    parser.add_argument("--expect-app", help="Expected foreground app")
    parser.add_argument("--final-action", help="After this named action only observe")
    parser.add_argument("--region", nargs=4, type=int, metavar=("LEFT","TOP","WIDTH","HEIGHT"),
                        help="Allow sending only this screen crop to the model and clicking within it")
    live = parser.add_mutually_exclusive_group()
    live.add_argument("--live-bw", action="store_true", help="Run an isolated MiniCPM worker on SSH host bw for this task")
    live.add_argument("--live-port", type=int, help="Local LiveVision worker, rolling context for the crop")
    parser.add_argument("--key", action="append", default=[])
    parser.add_argument("--hotkey", action="append", default=[])
    parser.add_argument("--type-text", action="store_true", help="Permission flag only. For browser input prefer desktop-pilot session fill LABEL with literal stdin")
    parser.add_argument("--scroll", action="store_true")
    parser.add_argument("--model", default="coder390")
    parser.add_argument("--port", type=int, default=28103)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--login-file")
    target.add_argument("--session", help="Reuse an open guide by dp- ID or auto. No new login or handoff.")
    parser.add_argument("--via")
    parser.add_argument("--write", action="store_true", required=True)
    parser.add_argument("--codex-390", action="store_true")
    args = parser.parse_args()
    if not sys.platform.startswith("linux"):
        parser.error("Use a Linux controller")
    if args.goal and (args.codex_390 or args.model != "coder390" or args.port != 28103):
        parser.error("--goal uses the controller local planner without nested delegation")
    if not args.goal and bool(args.open_app or args.auto) != bool(args.request_id):
        parser.error("--request-id is required with --open-app or --auto only")
    if args.session and (args.via or args.codex_390):
        parser.error("--session uses its existing route. Omit --via and --codex-390.")
    if args.auto:
        if args.region and not (args.app or args.anchor):
            args.browser = True
        if args.browser and args.app:
            parser.error("--browser cannot be combined with --app")
        if args.target_text is not None and (not args.browser or args.final_action or not args.target_text.strip()):
            parser.error("--target-text requires --browser and excludes --final-action")
        if args.expect_screen and (not (args.region or args.browser) or args.expect_label):
            parser.error("--expect-screen requires --browser or --region and excludes --expect-label")
        if not (args.app or args.anchor or args.browser) or not (args.expect_app or args.expect_label or args.expect_screen):
            parser.error("Use --app or --anchor plus --expect-app or --expect-label. Browser: --browser --expect-screen NEW_TEXT. No action sent.")
        if (args.live_port is not None or args.live_bw or args.scroll) and not (args.region or args.browser):
            parser.error("Visual operations require --region or --browser")
    elif any((args.target_text is not None, args.browser, args.expect_screen, args.app, args.anchor, args.expect_app, args.expect_label, args.final_action, args.region,
              args.live_port is not None, args.live_bw, args.key, args.hotkey, args.type_text, args.scroll)):
        parser.error("Scope and permission options require --auto")
    paths = locate()
    base = Path.home() / ".cache" / "desktop-pilot"
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    with ExitStack() as stack:
        home = stack.enter_context(tempfile.TemporaryDirectory(dir=base, prefix="dp-codex-"))
        if args.open_app:
            goal = f"打开 {args.open_app} 并核对前台应用"
            app = args.open_app
            profile = dict(request_id=args.request_id, goal=goal, model=args.model, port=args.port,
                           actions=[dict(name=goal, event=dict(action="open_app", app=app))],
                           final_action=goal, expect=dict(app=app))
        else:
            goal = sys.stdin.read(4097).rstrip("\r\n")
            if not goal or len(goal.encode()) > 4096 or "\n" in goal:
                parser.error("Expected one goal on stdin")
            if args.auto:
                if args.live_bw:
                    from live_bridge import bw_worker
                    args.live_port = stack.enter_context(bw_worker())
                scope = dict(browser=args.browser, apps=args.app, anchor=args.anchor, controls=True, keys=args.key,
                             hotkeys=args.hotkey, type_text=args.type_text, scroll=args.scroll,
                             region=args.region, live_port=args.live_port)
                if args.target_text is not None:
                    scope["target_text"] = args.target_text
                profile = dict(request_id=args.request_id, goal=goal, model=args.model, port=args.port,
                               hybrid=scope, final_action=args.final_action or "",
                               expect=dict(app=args.expect_app, label_prefix=args.expect_label, screen=args.expect_screen))
        if args.goal:
            result = attached_task(args.session, args.login_file, args.via, None, goal, args.request_id)
            if result is not None:
                return result
            native = ["--via", args.via] if args.via else []
            native += ["--desktop-goal", "--login-file", args.login_file, "--write"]
            body = dict(goal=goal)
            if args.request_id:
                body["request_id"] = args.request_id
            return subprocess.run([paths["cli"], *native], input=json.dumps(body).encode()).returncode
        if args.auto or args.open_app:
            args.desktop_task = os.path.join(home, "task.json")
            with os.fdopen(os.open(args.desktop_task, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as file:
                json.dump(profile, file)
        if not args.codex_390:
            result = attached_task(args.session, args.login_file, args.via, args.desktop_task, goal)
            if result is not None:
                return result
        native = ["--via", args.via] if args.via else []
        native += ["--desktop-task", args.desktop_task, "--login-file", args.login_file, "--write"]
        if args.codex_390:
            return delegate(paths, native, goal, home)
        return subprocess.run([paths["cli"], *native], input=json.dumps({"goal": goal}).encode()).returncode


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError, ValueError) as exc:
        sys.exit(f"DesktopPilot: {exc}")
