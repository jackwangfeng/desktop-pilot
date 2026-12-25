import io
import json
import unittest
from contextlib import contextmanager
from types import SimpleNamespace
from unittest.mock import patch

from scripts.vision.router import candidates, live_batch, option_boxes, resolve_profile, route, validate


def agent(*frames):
    rows = []
    for turn, png in enumerate(frames, 1):
        rows.append(
            {
                "type": "observation",
                "png_base64": png,
                "goal": "Review",
                "history": [],
                "allow": {"set_text": [], "invoke": ["Review"]},
                "observation": {
                    "turn": turn,
                    "width": 30,
                    "height": 30,
                    "controls": [
                        {"enabled": True, "name": "Review", "actions": ["invoke"]}
                    ],
                },
            }
        )
    return SimpleNamespace(
        stdout=map(json.dumps, rows + [{"ok": True}]), stdin=io.StringIO()
    )


def stats():
    return {"sessions": 0, "frames": 0, "requests": 0, "delegations": 0}


class RouterTests(unittest.TestCase):
    def test_auto_policy(self):
        policy = {"mode": "auto", "bw_model": "joy"}
        profile = {"condition": "ready", "required_label": "Lab", "routing": policy}
        task = {"goal": "Rome", "allow": {"set_text": ["City"], "invoke": ["Apply"]}}
        def engines():
            p = resolve_profile(task, profile)
            validate(task, p, {"City": "Rome"}, False)
            return p["trigger"]["engine"], p["selector"]["engine"]
        self.assertEqual(engines(), ("bw", "bw"))
        profile["fixed_form"] = True
        self.assertEqual(engines(), ("immediate", "bound"))
        policy["live_gate"] = True
        with self.assertRaisesRegex(ValueError, "cloud_not_allowed"):
            engines()
        policy["allow_cloud"] = "false"
        with self.assertRaisesRegex(ValueError, "invalid_routing_policy"):
            engines()
        policy["allow_cloud"] = True
        self.assertEqual(engines(), ("gpt_live", "bound"))
        profile["fixed_form"] = False
        self.assertEqual(engines(), ("gpt_live", "decisions"))
        policy["live_gate"] = False
        task["allow"]["invoke"].append("Preview")
        self.assertEqual(engines(), ("gpt_live", "decisions"))
        policy["allow_cloud"] = False
        self.assertEqual(engines(), ("bw", "bw"))

    def test_bound_requires_explicit_unique_form(self):
        p = {"trigger": {"engine": "immediate"}, "selector": {"engine": "bound"},
             "condition": "ready", "required_label": "Lab"}
        task = {"goal": "Rome", "allow": {"set_text": ["City"], "invoke": ["Apply"]}}
        with self.assertRaisesRegex(ValueError, "bound_form_required"):
            validate(task, p, {"City": "Rome"}, False)
        p["fixed_form"] = True
        task["allow"]["invoke"].append("Preview")
        with self.assertRaisesRegex(ValueError, "bound_form_required"):
            validate(task, p, {"City": "Rome"}, False)

    def test_bound_rechecks_pixels_after_delegation(self):
        a = agent("a", "a", "a", "a", "b", "b")
        rows = list(map(json.loads, a.stdout))
        for row in rows[:-1]:
            row["allow"] = {"set_text": ["City"], "invoke": ["Apply"]}
            row["observation"]["controls"] = [
                {"enabled": True, "name": "City", "actions": ["set_text"]}
            ]
        a.stdout = map(json.dumps, rows)
        s = stats()
        with patch("scripts.vision.router.time.sleep"):
            route(a, {"selector": {"engine": "bound"}}, {"City": "Rome"}, s,
                  prepared=(lambda _, turn: turn not in (1, 3), None))
        self.assertEqual([json.loads(x)["action"]["op"] for x in a.stdin.getvalue().splitlines()],
                         ["listen"] * 5 + ["set_text"])
        self.assertEqual((s["requests"], s["bound_proposals"]), (0, 1))


    def test_boxes_do_not_grant_coordinates_or_overwrite_existing_text(self):
        controls = [{"name": "Office", "enabled": True, "actions": ["set_text"]}]
        allow = {"set_text": ["Office"], "invoke": []}
        values = {"Office": "Rome"}
        options = candidates(allow, [], values, controls)
        obs = {
            "controls": controls,
            "regions": {"0": {"box_1000": [12, 20, 90, 70], "empty": True}},
        }
        self.assertEqual(option_boxes(options, obs), {"A": [12, 20, 90, 70]})
        self.assertEqual(set(options["A"]), {"op", "name", "value"})
        obs["regions"]["0"]["empty"] = False
        with self.assertRaisesRegex(ValueError, "field_occupied"):
            option_boxes(options, obs)
        with self.assertRaisesRegex(ValueError, "ambiguous_control"):
            candidates(allow, [], values, controls * 2)

    def test_current_page(self):
        allow = {"set_text": [], "invoke": ["Review", "Preview", "Finish"]}
        controls = [
            {"name": n, "enabled": True, "actions": ["invoke"]}
            for n in ("Review", "Reset", "Preview")
        ]
        history = [{"op": "invoke", "name": "Review"}]
        self.assertEqual(
            candidates(allow, history, {}, controls),
            {"A": {"op": "invoke", "name": "Preview"}},
        )
        controls[-1]["enabled"] = False
        self.assertEqual(candidates(allow, history, {}, controls), {})

    def test_same_step_cache(self):
        s = stats()
        a = agent("one", "two", "one", "three")
        route(
            a,
            {"condition": "visible"},
            {},
            s,
            prepared=(lambda *_: True, lambda *_: "A"),
        )
        self.assertEqual((s["cache_hits"], s["requests"]), (1, 3))
        self.assertEqual(
            [json.loads(x)["turn"] for x in a.stdin.getvalue().splitlines()],
            [1, 2, 3, 4],
        )

    def test_fresh_delegation_and_no_cross_task_cache(self):
        calls = []

        @contextmanager
        def fake_video(model, condition, total):
            def push(png, turn, rearm):
                calls.append(rearm)
                total["delegations"] = int(not rearm)
                return not rearm

            yield push

        p = {
            "trigger": {"engine": "gpt_live", "model": "test"},
            "selector": {"engine": "decisions"},
            "condition": "visible",
        }
        with (
            patch("scripts.vision.openai_live.video_gate", fake_video),
            patch(
                "scripts.vision.router.selector", return_value=lambda *_: "A"
            ) as connect,
            live_batch(p, {}) as one,
        ):
            one(agent("image"), {}, stats())
            a = agent("image", "image")
            s = stats()
            one(a, {}, s)
            self.assertEqual(calls, [0, 2, 0])
            self.assertEqual(s["requests"], 1)
            self.assertEqual(
                json.loads(a.stdin.getvalue().splitlines()[0])["action"]["op"], "listen"
            )
            connect.assert_called_once()
            p["condition"] = "other"
            with self.assertRaises(ValueError):
                one(agent("image"), {}, stats())

    def test_batch_stops_at_first_failure(self):
        from scripts.vision.router import run_windows

        args = SimpleNamespace(
            profile="p",
            window="123",
            task="t",
            values=None,
            skills=None,
            request_id=None,
            repair=False,
            next_window=[["456", "t", "v"], ["789", "t", "v"]],
        )
        profile = {
            "trigger": {"engine": "gpt_live"},
            "selector": {"engine": "decisions"},
        }
        with (
            patch(
                "scripts.vision.router.Path.read_text", return_value=json.dumps(profile)
            ),
            patch("scripts.vision.router.validate"),
            patch(
                "scripts.vision.router.run", side_effect=[{"ok": True}, {"ok": False}]
            ) as run,
        ):
            result = run_windows(args)
            self.assertFalse(result["ok"])
            self.assertEqual(run.call_count, 2)
            args.next_window = [["123", "t", "v"]]
            with self.assertRaises(ValueError):
                run_windows(args)
