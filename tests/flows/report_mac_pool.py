"""Summarize a three-way native-pool comparison from independently scored receipts."""
import json
from collections import Counter
from pathlib import Path
import sys

from score_mac_three import score

GROUPS = dict(single="单字段", pair="双字段", triple="三字段", steps="双字段加三步按钮",
              move="四步按钮换位", delay="换位加 80 ms 延迟")


def regressions(summary, primary, baseline):
    """No averages masking a failed task or slower task family."""
    failures = []
    for group, data in summary.items():
        new, old = data[primary], data[baseline]
        if new["n"] != old["n"] or any(r["passed"] != r["n"] or r["traps"] for r in (new, old)):
            failures.append(group + ".incomplete")
            continue
        for key in ("p50", "p95", "active_p50", "active_p95"):
            if new[key] > old[key]:
                failures.append(group + "." + key)
    return failures


def report(root, output):
    cases = json.loads((root / "cases.json").read_text())
    primary = "named" if cases and "named" in cases[0]["order"] else "warm"
    modes = {primary: "DP 按名称" if primary == "named" else "DP 新版",
             "previous": "DP 旧版", "ff": "Freefall"}
    staged = cases and "staged" in cases[0]["order"]
    labels = GROUPS
    baseline = "previous"
    if staged:
        primary, baseline = "staged", "named"
        modes = {"staged":"DP 聚焦按键", "named":"DP AXPress", "ff":"Freefall"}
        labels = {k: GROUPS[k] for k in ("steps","move","delay")}
        for group in labels:
            counts = Counter(tuple(c["order"]) for c in cases if c["group"] == group)
            if len(counts) != 6 or len(set(counts.values())) != 1:
                raise ValueError("unbalanced staged orderings")
    orders = Counter(tuple(c["order"]) for c in cases)
    if (len(orders) != 6 or len(set(orders.values())) != 1 or
            any(set(order) != set(modes) for order in orders)):
        raise ValueError("need all six orderings equally represented")
    groups = Counter(c["group"] for c in cases)
    if set(groups) != set(labels) or len(set(groups.values())) != 1:
        raise ValueError("need all expected task groups equally represented")
    for i, case in enumerate(cases):
        if case["shift"] not in ("0", "1"):
            raise ValueError("unknown layout")
        shifted = case["shift"] == "1"
        count = len(case["fields"])
        expected = [[215 if shifted else 155, 275 - 65 * (count-1-j if shifted else j)]
                    for j in range(count)]
        for engine in modes:
            positions = root / f"{i}-{engine}.events.positions"
            if json.loads(positions.read_text()) != expected:
                raise ValueError(f"incorrect input layout in {positions}")
    summary = score(root, output.with_suffix(".csv"))
    all_rows = summary["all"]
    lines = []

    def table(columns, rows):
        lines.append("| " + " | ".join(columns) + " |")
        lines.append("|---" + "|---:" * (len(columns)-1) + "|")
        for row in rows:
            lines.append("| " + " | ".join(str(x) if x is not None else "—" for x in row) + " |")
        lines.append("")

    def overview():
        for key, label in [("n", "尝试次数"), ("passed", "成功次数"), ("traps", "误触干扰按钮"),
                           ("setup_ms", "准备 P50"), ("p50", "任务 P50"), ("p95", "任务 P95"),
                           ("active_p50", "就绪后 P50"), ("active_p95", "就绪后 P95")]:
            yield [label, *[all_rows[m][key] for m in modes]]

    def paired():
        for other in (baseline, "ff"):
            for key, label in [("ms", "全程"), ("active_ms", "就绪后"), ("setup_ms", "准备")]:
                r = all_rows[primary + "_vs_" + other + "_" + key]
                yield [modes[other], label, r["win"], r["loss"], r["tie"], r["unpaired"], r["saved_p50"]]

    lines.append("## 总体结果\n")
    table(["指标", *modes.values()], overview())
    lines.append("## 新版逐题比较\n")
    lines.append("每题用对照耗时减去新版耗时，正数代表新版更快。只比较双方都成功的题，单独列出未配对次数。\n")
    table(["对照", "阶段", "胜", "负", "平", "未配对", "节省时间中位数（ms）"], paired())
    for metric, title in [("p50", "任务"), ("active_p50", "就绪后")]:
        lines.append(f"## {title} P50（ms）\n")
        rows = []
        for group, label in labels.items():
            data = summary[group]
            pair = data[primary + "_vs_ff_" + ("ms" if metric=="p50" else "active_ms")]
            rows.append([label, *[data[m][metric] for m in modes], pair["win"], pair["loss"],
                         pair["tie"], pair["unpaired"]])
        table(["任务", *modes.values(), "对 Freefall 胜", "负", "平", "未配对"], rows)
    lines.append("## 多步任务分段 P50（ms）\n")
    lines.append("首段从就绪到应用首次按钮回调，含填表。后段从首次按钮回调到最后回调，含等待界面变化。各段中位数不能直接相加。\n")
    rows = []
    for group in ("steps", "move", "delay"):
        for key,label in (("first_ms", "首段"), ("remaining_ms", "后段")):
            rows.append([GROUPS[group], label, *[summary[group][m][key] for m in modes]])
    table(["任务", "阶段", *modes.values()], rows)
    if staged:
        lines.append("## 连续按钮比较\n")
        lines.append("每题从首次按钮回调到最后回调。胜负仅计双方都成功的任务，节省时间取逐题差值的中位数。\n")
        rows = []
        for group,label in {"all":"全部",**labels}.items():
            pair = summary[group]["staged_vs_ff_remaining_ms"]
            rows.append([label, *[summary[group][m]["remaining_ms"] for m in modes],
                         pair["win"],pair["loss"],pair["tie"],pair["unpaired"],pair["saved_p50"]])
        table(["任务",*modes.values(),"对 Freefall 胜","负","平","未配对","节省（ms）"],rows)
        table(["连续按钮 P95（ms）", *modes.values()],
              [[label, *[summary[g][m]["remaining_p95"] for m in modes]]
               for g,label in {"all":"全部", **labels}.items()])
        methods = {e:Counter() for e in (primary,baseline)}
        for line in root.with_suffix(".jsonl").read_text().splitlines():
            r = json.loads(line)
            engine = r["engine"]
            if engine in methods:
                via = r["methods"]
                if r["passed"] and len(via) != len(cases[r["i"]]["actions"]):
                    raise ValueError("missing action methods")
                if not set(via) <= {"ax_press","focused_key"} or (engine==baseline and "focused_key" in via):
                    raise ValueError("unexpected action method")
                methods[engine].update(via)
        lines.append("## 实际按钮路径与回退检查\n")
        table(["执行器", "聚焦按键", "AXPress"], [[modes[e],v["focused_key"],v["ax_press"]]
                                         for e,v in methods.items()])
        table(["任务", *modes.values()], [[label+" 全程 P95（ms）", *[summary[g][m]["p95"] for m in modes]]
                                        for g,label in labels.items()])
        issues = regressions(summary,primary,baseline)
        lines.append("对照同一构建的 AXPress。要求两组全部成功且无误触，整体及每类的全程、就绪后 P50 和 P95 均不得变慢。\n")
        lines.append("未通过的指标为 " + "、".join(issues) if issues else "本次样本通过检查。")
    output.with_suffix(".md").write_text("\n".join(lines), encoding="utf-8")
    return summary


if __name__ == "__main__":
    result = report(Path(sys.argv[1]), Path(sys.argv[2]))
    print(json.dumps(result, indent=2))
    if "--gate" in sys.argv[3:]:
        if "staged" not in result["all"]:
            sys.exit("gate requires a staged comparison")
        if regressions(result, "staged", "named"):
            sys.exit(1)
